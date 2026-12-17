//! LRU+TTL 通用缓存（memgov 邻接扩展域）。
//!
//! log-embed 埋点（级别规范：正常流转=debug / 显式清扫=info；target
//! `skeleton::cache[::phase]`，字段化纪律见 lib.rs `embed_event!` 注）：
//! evict=TTL 惰性单条 debug（kind/过期累计）、满插清扫 debug（kind/僵尸数，
//! 真回收才发）、容量淘汰 debug（kind/LRU 序/残留）；purge=显式清扫 info
//!（回收数/残留）。
//!
//! **发点在缓存锁之外、且在被退休值析构之后**（issue#203）：锁内只收集紧凑
//! 事实（事件种类、计数、决策布尔），解锁 → 析构退休批 → 才调订阅者。故订阅者
//! 可重入本缓存（不自锁）、可 panic（`embed_event!` 的 panic 边界吸收：不投毒、
//! 不打断已提交的操作）、可阻塞（不再挡住全体缓存用户）。**事件不带键指纹**：
//! `K::Hash` 是采用方代码，诊断不得为一次已提交的变更多跑一次用户 Hash
//!（Round 3 拍板，#221 §4）；`K` 亦无 Debug/Display bound——加 bound = 公共 API
//! 破坏性变更。单线程面（[`LruCache`]/[`TtlCache`]）同理：事件在整次插入收尾
//! 之后才发。
//!
//! 常驻零依赖件：纯 std，无 feature 门。与 `memgov` 的分工：memgov=
//! 有界容器族（BTreeMap 序淘汰，`K: Ord`，首键退化语义）；本模块=精确 LRU+
//! TTL 缓存域（`K: Eq + Hash + Clone`）。memgov `Eviction` 头注「LRU/TTL→moka
//! 对表，不在此实现」的缺口由本模块兑现（moka 重依赖不采——零依赖纪律；
//! Guava Cache / moka 语义面对表见 cache 域性能锚（本地留存，未入库））。
//!
//! # O(1) 结构（拍板点：真双向链，非键序退化）
//!
//! `HashMap<K, u32>` 键→槽号 + `Vec<Slot>` arena + 槽内 `u32 prev/next` 双向
//! 链 + free list。**零 unsafe**（索引代指针）。两条被否路线的坑面：
//!
//! - `std::collections::LinkedList`：cursor 无跨突变稳定性、按元素定位 O(n)
//!   ——move-to-front 退化 O(n)，结构性不可用；
//! - BTreeMap 键序退化：get=touch 需重组键（recency 进键），同样逃不掉
//!   `K: Clone` 且 O(log n)——被 arena 严格支配，不取。
//!
//! `K: Clone` bound 的历史来源：std `HashMap` 键单一所有权（map 与 arena 槽各
//! 需一份）。**#251 预哈希索引后 clone 路径已结构性消失**——索引只存 64 位
//! 指纹（`HashMap<u64, u32>` + 槽内冲突链，#251），arena 槽持有唯一键所有权，
//! 任何路径都不再调 `K::clone`（bound 保留：移除属 API 放宽，留待破坏性窗口，
//! 本 rustdoc 如实声明）。**单线程面 get 热路径零 clone 零分配**；共享面读面
//! 返 owned ⇒ 读路径有 `V::clone`，且该 clone 在 cache 锁内执行（Arc 化移锁外
//! 已评估并否决，见下方「锁边界契约」）。
//!
//! # 语义拍板
//!
//! | 面 | 拍板 | 依据 |
//! |---|---|---|
//! | get 是否 touch | **touch**（刷新 recency） | Guava/moka/lru 同口径 |
//! | 不 touch 读面 | `peek` / `peek_mut`（peek_mut=「更新值不刷新 recency」显式面） | lru crate 高频 issue（get 强制 &mut 惊吓调用方） |
//! | TTL 形态 | 逐条 expire-after-write（insert 带过期，覆盖重置计时） | Guava expireAfterWrite 逐键投影 |
//! | 双界交互 | 满时**先清过期再逐 LRU 尾**（过期条目永不把活条目挤出去，当清得动时） | Guava maintenance 语义的确定性化 |
//! | 惰性过期 | get/peek 触碰即回收 + `expired` 计数（fail-visible）；`len()`=物理条数（回收前僵尸占容，如实声明）；`purge_expired` 显式清扫 | moka「过期条目暂占容量至 maintenance」的显式化 |
//! | 时钟 | 只消费单调面 `now_instant`（clock armor #19；回拨结构性排除） | MockClock 后退类型层不可表达 |
//! | 并发 | 单线程面 [`LruCache`]/[`TtlCache`]（`&mut self`）；共享面
//!   [`SyncLruCache`]/[`SyncTtlCache`]（内部 `Mutex` 短临界区 + 原子计数，
//!   poison fail-fast，无后台线程） | 契约收窄 + 并发批（issue#1-3）兑现 |
//! | 锁边界 | 共享面：键 `Hash` 在**锁外**（#251 预哈希索引：查询指纹在取锁
//!   前算好；删除路径用槽存指纹，零用户 Hash）；临界区内仍跑的用户代码只剩
//!   **`Eq`**（指纹命中候选的全键比较）与读路径 **`V::clone`** ⇒ 须**快、
//!   不 panic、不得重入同一个缓存** | 显式限制文档化（issue#82/#83；Eq 与
//!   值克隆的锁外化需 Arc 存储/乐观读，均与「remove/pop_lru 移动出 owned V
//!   且不需 Clone」的公开契约冲突——否决记录见「锁边界契约」节） |
//!
//! # 锁边界契约（共享面：`Hash` 已出锁，`Eq`/`V::clone` 仍在锁内）
//!
//! 共享面用**一把 `Mutex` 串行化全部状态变更**。#251 把**键 `Hash` 全部移出
//! 锁**（预哈希索引：查询指纹在取锁前由调用方线程算好，`Eq` 只在指纹相等
//! 的候选上做全键比较；删除路径消费槽存指纹，零用户 Hash、零用户代码）；
//! 此前 #71 已把**退休值析构**移出锁、#101 已把**注入 `Clock` 的取样**移出
//! 锁。逐条边界如下（issue#82/#83/#101/#251）。
//!
//! ## 键 `Hash` 在锁外（issue#251 预哈希索引）
//!
//! 索引 = `HashMap<u64, u32>`（指纹 → 槽号头）+ 槽内 `h64`/`h_next` 同指纹
//! 冲突链。查询流程：**取锁前**用每缓存随机种子的 FNV-1a 64 折叠器算查询
//! 指纹（用户 `K::Hash`/`Q::Hash` 在调用方栈上执行，多线程天然并行）→ 锁内
//! 沿冲突链做全键 `Eq` 比较。插入/覆盖/删除：
//!
//! - **插入/覆盖**：指纹在取锁前算好随值传入；链头插 O(1)；
//! - **删除**（`remove`/`pop_lru`/`retain`/淘汰/清扫）：消费**槽存指纹**，
//!   链摘除 O(链长)——链长 = 同指纹的真实碰撞数（诚实声明：恶意同指纹键
//!   使链退化线性；种子随机化对齐 std `HashMap` 的 HashDoS 姿态，指纹非
//!   密码学面）；
//! - **指纹一致性**靠 `Hash`/`Borrow` 契约（`k == q ⇒ hash(k) == hash(q)`，
//!   与 std `HashMap` 的 `Borrow<Q>` 查表同一保证）；
//! - 索引 rehash 只搬整数，**零用户代码**。
//!
//! ## 键 `Eq` 仍在锁内（issue#82 剩余面）
//!
//! 指纹相等的候选槽上做全键比较：`K::Eq`/`Q::Eq`（`Borrow<Q>` 路径）**在
//! 内部 mutex 下执行**（每槽一次，命中即停；不同指纹的键零比较）⇒ 必须
//! **快、不 panic、不得重入同一个缓存**（重入 = 非重入 mutex 自死锁；
//! panic = 投毒锁，后续访问全部 fail-fast）。
//!
//! ## 读路径 `V::clone` 仍在锁内（issue#83；Arc 化否决记录）
//!
//! 读族返回 owned 值 ⇒ 克隆在锁内发生。四个调用点：
//!
//! - [`SyncLruCache::get`]：`get_mut_prehashed(..).map(|v| v.clone())`；
//! - [`SyncLruCache::peek`]：`peek_prehashed(..)` 后 `.cloned()`；
//! - [`SyncTtlCache::get`]：过期检查 + LRU touch 之后 `e.value.clone()`；
//! - [`SyncTtlCache::peek`]：过期检查之后 `e.value.clone()`。
//!
//! ⇒ **值契约**：`V::clone` **在内部 mutex 下执行** ⇒ 必须**快、不 panic、
//! 不得重入同一个缓存**。
//!
//! **「clone outside lock after pinning/Arc storage」否决记录（#251 评估）**：
//! 槽值改存 `Arc<V>` 后读路径确可出锁克隆，但
//! [`SyncLruCache::remove`](crate::cache::SyncLruCache::remove)/
//! [`SyncLruCache::pop_lru`](crate::cache::SyncLruCache::pop_lru)
//! 的公开契约是「移动出 owned `V`、**不需要 `V: Clone`**」——并发读者持
//! `Arc` 克隆期间 `try_unwrap` 必失败，无 `V: Clone` 就无法交还值（阻塞/自旋/
//! 改签名都属破坏契约）。乐观读（世代校验后无锁克隆）同理与该契约冲突。
//! 故 `V::clone` 保持锁内 + 本显式契约，文档如实不假装已修。
//!
//! ## `K::clone` 路径消失（#251，比 #80 更强）
//!
//! #80 曾用两阶段插入把 map 侧键副本的 `K::clone` 移出锁；#251 预哈希索引
//! 后 map 不再存键副本 ⇒ **任何路径都不调 `K::clone`**（插入直接把传入键
//! 放进 arena 槽）。`K: Clone` bound 保留（移除属 API 放宽，留待破坏性窗口）。
//! 两阶段插入机制随之删除：共享面 `insert` 回到单临界区（指纹预算 + 锁内
//! 直插），线性化点不变（临界区内回填后判定通过那一刻）。
//!
//! ## 注入 `Clock` 在锁外（issue#101）
//!
//! [`SyncTtlCache`] 的全部 `Clock::now_instant` 取样都在 cache mutex **之外**——
//! 含满插清扫用的时间快照（取锁前读取，锁内只消费该不可变值）。
//! ⇒ 自定义 `Clock` 可在 `now_instant` 内重入本缓存读面（`len`/`contains`/`get`）
//! 而不自锁、panic 也不投毒 cache。代价：取样与取锁之间刚过期的条目留到下次
//! 惰性访问/清扫（惰性 TTL 语义，不为更晚的纳秒快照把注入依赖带进锁内）。
//!
//! ⚠️ 三类边界**分开记**：**`Clock` 与键 `Hash` 在锁外**；键 `Eq` 与读路径
//! `V::clone` **仍在锁内**。
//!
//! ## 既有 API 属性（未被本契约改动）
//!
//! [`SyncLruCache::remove`]/[`SyncLruCache::pop_lru`] 与
//! [`SyncTtlCache::remove`]/[`SyncTtlCache::pop_lru`] 仍**移动出 owned `V`**，
//! **不需要 `V: Clone`**；只有返回 owned 值的读族 API（`get`/`peek`）要求
//! `V: Clone`。
//!
//! ## 单线程面区分
//!
//! [`LruCache`]/[`TtlCache`] **无共享 mutex** ⇒ 不存在锁内用户代码问题；
//! `Hash`/`Eq` 在**调用方栈上同步执行**（调用方自担慢/重入/panic 后果，
//! 与锁无关）。
//!
//! # Examples
//!
//! ```
//! use std_ext::cache::LruCache;
//!
//! let mut c = LruCache::new(2);
//! c.insert("a", 1);
//! c.insert("b", 2);
//! assert_eq!(c.get(&"a"), Some(&1)); // get=touch：a 变最新
//! c.insert("c", 3); // 满逐 LRU 尾 → 逐 b（a 刚被 touch）
//! assert_eq!(c.get(&"b"), None);
//! assert_eq!(c.get(&"a"), Some(&1));
//! assert_eq!(c.get(&"c"), Some(&3));
//! ```
//!
//! TTL 面走 [`TtlCache`]（MockClock 确定性时间线，零真睡测试）：
//!
//! ```
//! use std::sync::Arc;
//! use std::time::Duration;
//! use std_ext::cache::TtlCache;
//! use skeleton::clock::{Clock, MockClock};
//!
//! let clock = Arc::new(MockClock::new());
//! let mut c = TtlCache::new(clock.clone(), 4);
//! c.insert("k", 1, Duration::from_millis(100));
//! clock.advance(Duration::from_millis(99));
//! assert_eq!(c.get(&"k"), Some(&1)); // 99ms < 100ms：活
//! clock.advance(Duration::from_millis(1));
//! assert_eq!(c.get(&"k"), None); // 惰性过期：触碰即回收
//! assert_eq!(c.expired(), 1); // fail-visible 过期计数
//! ```

use std::borrow::Borrow;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use skeleton::clock::Clock;

/// 链尾哨兵：`u32::MAX` 不可能成为槽号（构造期 `cap <= u32::MAX - 1` 断言）。
const NONE: u32 = u32::MAX;

/// 索引→live 槽不变量（所有 mutator 共同维护：桶表只指 live 槽、live 槽键值
/// 恒存在、live 槽必在其指纹所在桶的链上）。
const INV_LIVE: &str = "cache 不变量：桶表恒指向 live 槽（键值恒存在且在桶链上）";

/// fibonacci 乘数的奇化半值（`0x9E37_79B9_7F4A_7C15 >> 1`）：桶号混淆用。
const FIBONACCI_HALF: u64 = 0x4F1B_BDCB_D5C3_DA0B;

/// 桶号混淆（fibonacci 乘法 + 高低异或折叠）：把用户指纹映射进 2^n 桶。
/// FNV-1a 输出的高位弱位面靠折叠补偿；纯整数运算，零用户代码。
#[inline]
fn bucket_of(h64: u64, mask: usize) -> usize {
    let folded = h64 ^ (h64 >> 32);
    (folded.wrapping_mul(FIBONACCI_HALF) as usize) & mask
}

/// ≥n 的最小 2 的幂（桶表容量；下限 16 桶）。
fn next_pow2(n: usize) -> usize {
    n.checked_next_power_of_two()
        .map(|cap| cap.max(16))
        .expect("桶表容量溢出 usize（cap 断言已排除 u32::MAX-1 槽，不可达）")
}

/// FNV-1a 64 的素数（RFC 9923 同族；与 `hash::stable64` 同一算法族）。
const FNV64_PRIME: u64 = 0x0000_0100_0000_01b3;

/// 每缓存随机种子（#251 预哈希索引）：std `RandomState`（SipHash 随机键）派生，
/// 跨缓存互异 ⇒ 指纹碰撞面与 std `HashMap` 的随机化姿态同级（非密码学面）。
/// 种子只进折叠器初值；迭代/清扫/recency 全走 arena 与链，索引序不外泄 ⇒
/// 种子不可被外部观察。
fn fresh_seed() -> u64 {
    RandomState::new().hash_one(0x251_u64)
}

/// 预哈希指纹器（#251）：把用户 `Hash` 写入的字节流折叠成 64 位指纹
///（FNV-1a 64，种子作初值）。确定性、零分配、全栈上执行——共享面在**取锁
/// 前**调用，用户 `K::Hash`/`Q::Hash` 因此不进 cache 临界区。
struct KeyHasher {
    state: u64,
}

impl KeyHasher {
    #[inline]
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }
}

impl Hasher for KeyHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.state
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.state ^= u64::from(b);
            self.state = self.state.wrapping_mul(FNV64_PRIME);
        }
    }
}

/// 一次性指纹：`seed` 种子 + 用户 `Hash` 折叠（查询/插入共入口，保证同值同
/// 指纹；`Borrow` 契约下 `K` 与其 `Q` 投影产生同指纹）。
#[inline]
fn hash_with_seed<Q: Hash + ?Sized>(seed: u64, key: &Q) -> u64 {
    let mut h = KeyHasher::new(seed);
    key.hash(&mut h);
    h.finish()
}

/// 退休批（issue#71）：已从 cache 摘除、但**尚未析构**的用户键值所有权。
///
/// 共享面（[`SyncLruCache`]/[`SyncTtlCache`]）的临界区内就**本批退休面**而言只做
/// 簿记与所有权转移——本批在**解锁之后**才析构：用户 `K::drop`/`V::drop` 不再跑在
/// cache 锁内（重入析构不再自锁死；析构 panic 也不投毒 cache）。
///
/// 两件各自至多一件（单次 mutator 的退休面；#251 起 map 不再存键副本，
/// 退休面只有 arena 键与值）：
/// - `slot_key`：arena 侧槽键；覆盖路径也含「未被采用」的传入键；
/// - `value`：值（覆盖旧值 / 淘汰值 / 清扫回收值）。
struct Retired<K, V> {
    slot_key: Option<K>,
    value: Option<V>,
}

impl<K, V> Retired<K, V> {
    /// 空批（本次 mutator 无退休件）。
    const fn empty() -> Self {
        Self {
            slot_key: None,
            value: None,
        }
    }

    /// 退休件析构（共享面在**解锁之后**调用）：顺序固定 = arena 键 → 值。
    ///
    /// 显式拆走两件套再析构（不靠字段自动 drop 的隐式顺序）：析构顺序写在
    /// 代码里，且「所有权已转移、析构时机由调用方掌控」是本类型的全部语义。
    fn retire(self) {
        let Self { slot_key, value } = self;
        drop(slot_key);
        drop(value);
    }
}

/// arena 槽：键值取 `Option` 承载「腾位」（零 unsafe 下键值出槽的占位代价，
/// `Option` 无 niche 时各多 1 字节标签——用安全换掉裸指针自指链）。
#[derive(Debug)]
struct Slot<K, V> {
    key: Option<K>,
    value: Option<V>,
    /// recency 链：prev/next 槽号（`NONE`=边界）。
    prev: u32,
    next: u32,
    /// 预哈希指纹（#251）：入槽时由调用方算好存住 ⇒ 删除路径（pop_lru/
    /// remove/retain/淘汰/清扫）零用户 `Hash`；同桶槽经 `h_next` 成链。
    h64: u64,
    /// 同桶链的下一槽号（`NONE`=链尾）。链内槽先比槽存 `h64`（整数）再全键
    /// `Eq`——不同指纹的槽零用户代码、零比较成本。
    h_next: u32,
}

/// O(1) LRU 内核（私有）：预哈希桶表（`Vec<u32>` 开放寻址分桶头，桶 =
/// fibonacci 混淆(槽存 h64) & mask）+ arena + 双向链 + free list。
/// head=最新，tail=最旧；`len` 以槽账为权威（live = slots - free）。
/// #251：查询指纹由调用方在锁外（共享面）或栈上（单线程面）算好传入；
/// 删除路径消费槽存指纹 ⇒ 内核任何路径零用户 `Hash`、零二次哈希（桶号直接
/// 由槽存 h64 整数运算得出，无 std HashMap 再哈希层），锁内只剩 `Eq`。
#[derive(Debug)]
struct LruCore<K, V> {
    /// 桶表：每桶存该桶链的头槽号（`NONE`=空桶）；容量 2 的幂，负载因子
    /// ≤2（超过即重建，重建只重挂整数头，零用户代码）。
    buckets: Vec<u32>,
    /// `buckets.len() - 1`（位与取桶号；buckets 空时无读者——重建先行）。
    bucket_mask: usize,
    /// 每缓存随机种子（折叠器初值；`fresh_seed` 派生，不外泄）。
    seed: u64,
    slots: Vec<Slot<K, V>>,
    free: Vec<u32>,
    head: u32,
    tail: u32,
    cap: usize,
}

impl<K: Eq + Hash + Clone, V> LruCore<K, V> {
    /// live 槽数（slots 账面 - free 池）。
    fn live_count(&self) -> usize {
        self.slots.len() - self.free.len()
    }

    /// 桶表重建/扩容（整数重挂，零用户代码）：容量 = max(16, 2 的幂)，
    /// 负载因子收敛 ≤2。遍历全部槽账（含 free 槽跳过——`key.is_none()`）。
    fn rebuild_buckets(&mut self) {
        let target = next_pow2((self.live_count() + 1) * 2);
        self.buckets = vec![NONE; target];
        self.bucket_mask = target - 1;
        for idx in 0..self.slots.len() {
            if self.slots[idx].key.is_none() {
                continue;
            }
            let idx32 = idx as u32;
            let b = bucket_of(self.slots[idx].h64, self.bucket_mask);
            self.slots[idx32 as usize].h_next = self.buckets[b];
            self.buckets[b] = idx32;
        }
    }
}

impl<K: Eq + Hash + Clone, V> LruCore<K, V> {
    fn new(cap: usize) -> Self {
        Self::with_seed(cap, fresh_seed())
    }

    fn with_seed(cap: usize, seed: u64) -> Self {
        assert!(
            cap > 0 && cap <= (u32::MAX - 1) as usize,
            "cache::new: cap 必须 >0 且 <= u32::MAX-1（槽号 u32 哨兵 NONE=u32::MAX）"
        );
        // `cap` 是**淘汰上界**，不是预分配额度：`HashMap::with_capacity(cap)` +
        // `Vec::with_capacity(cap)` 会在构造瞬间吃掉 `cap × (Slot + 桶)` 字节，
        // 与实际条目数无关（`LruCache::new(65535)` 实测 7.63 MB 构造即驻留）。
        // 惰性增长：只在真正插入时按几何扩容，满载后仍收敛到同一上界。
        Self {
            buckets: Vec::new(),
            bucket_mask: 0,
            seed,
            slots: Vec::new(),
            free: Vec::new(),
            head: NONE,
            tail: NONE,
            cap,
        }
    }

    fn len(&self) -> usize {
        self.live_count()
    }

    fn capacity(&self) -> usize {
        self.cap
    }

    /// 键→指纹（用户 `Hash` 在调用方上下文执行：共享面取锁前、单线程面栈上；
    /// 只读、不分配）。
    #[inline]
    fn hash_query<Q>(&self, k: &Q) -> u64
    where
        Q: Hash + ?Sized,
    {
        hash_with_seed(self.seed, k)
    }

    /// 指纹→槽号（桶链内先比槽存指纹再全键比较；`Q::Eq` 是锁内剩余的用户
    /// 代码，显式契约；不同指纹的槽零用户代码零比较）。
    fn lookup<Q>(&self, h64: u64, q: &Q) -> Option<u32>
    where
        K: Borrow<Q>,
        Q: Eq + ?Sized,
    {
        // 空桶表（首次插入前的冷态）零读者：直接 miss——重建闸在 insert_new。
        if self.buckets.is_empty() {
            return None;
        }
        let mut cur = self.buckets[bucket_of(h64, self.bucket_mask)];
        while cur != NONE {
            let s = &self.slots[cur as usize];
            if s.h64 == h64 && s.key.as_ref().expect(INV_LIVE).borrow() == q {
                return Some(cur);
            }
            cur = s.h_next;
        }
        None
    }

    /// 链头插（新槽挂到其指纹所在桶的链头；扩容判定归
    /// [`Self::rebuild_buckets`]，由 `insert_new` 在链接前调用）。
    fn index_link(&mut self, h64: u64, idx: u32) {
        let b = bucket_of(h64, self.bucket_mask);
        self.slots[idx as usize].h_next = self.buckets[b];
        self.buckets[b] = idx;
    }

    /// 链摘除（消费槽存指纹定位；O(桶链长)，期望 O(1+负载)）。
    fn index_unlink(&mut self, idx: u32) {
        let h64 = self.slots[idx as usize].h64;
        let b = bucket_of(h64, self.bucket_mask);
        let mut cur = self.buckets[b];
        if cur == idx {
            self.buckets[b] = self.slots[idx as usize].h_next;
        } else {
            loop {
                let next = self.slots[cur as usize].h_next;
                debug_assert_ne!(next, NONE, "桶链断裂：待摘槽必在链上");
                if next == idx {
                    self.slots[cur as usize].h_next = self.slots[idx as usize].h_next;
                    break;
                }
                cur = next;
            }
        }
        self.slots[idx as usize].h_next = NONE;
    }

    /// 链摘除（prev/next 复位 NONE；head/tail 边界同步）。
    fn unlink(&mut self, idx: u32) {
        let (prev, next) = {
            let s = &self.slots[idx as usize];
            (s.prev, s.next)
        };
        match prev {
            NONE => self.head = next,
            p => self.slots[p as usize].next = next,
        }
        match next {
            NONE => self.tail = prev,
            n => self.slots[n as usize].prev = prev,
        }
        let s = &mut self.slots[idx as usize];
        s.prev = NONE;
        s.next = NONE;
    }

    /// 链头插入（新最新）。
    fn push_front(&mut self, idx: u32) {
        let old_head = self.head;
        {
            let s = &mut self.slots[idx as usize];
            s.prev = NONE;
            s.next = old_head;
        }
        if old_head != NONE {
            self.slots[old_head as usize].prev = idx;
        } else {
            self.tail = idx;
        }
        self.head = idx;
    }

    /// touch：已在头则免操作（同键连击 O(1) 恒定）。
    fn move_to_front(&mut self, idx: u32) {
        if self.head != idx {
            self.unlink(idx);
            self.push_front(idx);
        }
    }

    /// 逐 LRU 尾（最旧）：返回 (键, 值)；空链 `None`。索引条目同步清除
    ///（消费槽存指纹，零用户 `Hash`——#251）。
    fn pop_lru(&mut self) -> (Option<(K, V)>, Retired<K, V>) {
        let idx = self.tail;
        if idx == NONE {
            return (None, Retired::empty());
        }
        self.unlink(idx);
        let (key, value) = {
            let slot = &mut self.slots[idx as usize];
            (
                slot.key.take().expect(INV_LIVE),
                slot.value.take().expect(INV_LIVE),
            )
        };
        self.index_unlink(idx);
        self.free.push(idx);
        (
            Some((key, value)),
            Retired {
                slot_key: None,
                value: None,
            },
        )
    }

    /// 逐 LRU 尾并**全额退休**（arena 键 + 值 + map 键副本全进退休批，不交还
    /// 调用方）。
    ///
    /// 容量淘汰面用本方法：被逐者的两份键所有权与值全部延后到解锁后析构
    /// （issue#71——用户析构不在临界区内跑）。
    fn evict_tail(&mut self) -> Retired<K, V> {
        let (pair, mut retired) = self.pop_lru();
        if let Some((slot_key, value)) = pair {
            retired.slot_key = Some(slot_key);
            retired.value = Some(value);
        }
        retired
    }

    /// 存在即覆盖（更新值 + touch；len 不变、不触发淘汰）；**不存在则原样退回**
    /// `(指纹, 键, 值)` 交还调用方。
    ///
    /// 存在性判定走预哈希指纹 + 链上 `K::Eq`（传入键的 `K::Hash` 由调用方在
    /// 本方法之前完成——#251：内核路径零用户 `Hash`）。覆盖路径**不调
    /// `K::clone`**（#251 起任何路径都不 clone）。
    fn overwrite_if_present(&mut self, h64: u64, k: K, v: V) -> Result<Retired<K, V>, (u64, K, V)> {
        let idx = self.lookup(h64, &k);
        match idx {
            Some(idx) => {
                let old = self.slots[idx as usize].value.replace(v);
                self.move_to_front(idx);
                Ok(Retired {
                    // 传入键未被采用（缓存里存的是旧键）⇒ 退休（解锁后析构）。
                    slot_key: Some(k),
                    value: old,
                })
            }
            None => Err((h64, k, v)),
        }
    }

    /// 新键插入（指纹已由调用方算好传入 ⇒ 内核零用户 `Hash`，#251）。
    ///
    /// 容量淘汰 → 取槽（存指纹）→ 索引链头插 → 挂 recency 链。退休批（被逐
    /// 键值）交还调用方在解锁后析构（issue#71）。
    fn insert_new(&mut self, h64: u64, k: K, v: V) -> (bool, Retired<K, V>) {
        let mut evicted = false;
        let mut retired = Retired::empty();
        if self.live_count() >= self.cap {
            retired = self.evict_tail();
            evicted = true;
        }
        let idx = match self.free.pop() {
            Some(i) => {
                self.slots[i as usize].h64 = h64;
                i
            }
            None => {
                let i = self.slots.len();
                assert!(
                    i <= (u32::MAX - 1) as usize,
                    "cache 槽号溢出（cap 断言漏网）"
                );
                self.slots.push(Slot {
                    key: None,
                    value: None,
                    prev: NONE,
                    next: NONE,
                    h64,
                    h_next: NONE,
                });
                i as u32
            }
        };
        // 桶表容量闸：负载因子收敛 ≤2（重建 = 整数重挂，零用户代码——
        // 新键扩容路径才触发，稳态 get/覆盖插入零重建零分配）。
        if (self.live_count() + 1) * 2 > self.buckets.len() {
            self.rebuild_buckets();
        }
        self.index_link(h64, idx);
        let slot = &mut self.slots[idx as usize];
        slot.key = Some(k);
        slot.value = Some(v);
        self.push_front(idx);
        (evicted, retired)
    }

    /// 插入/覆盖（**任何路径不调 `K::clone`**——#251 预哈希索引后 map 无键
    /// 副本；`K::Hash` 由调用方在临界区外完成后随键传入）。
    ///
    /// 键已存在 ⇒ 覆盖（传入键作为「未被采用」进退休批，解锁后析构）；不
    /// 存在 ⇒ 新键插入（[`Self::insert_new`]）。
    fn insert(&mut self, h64: u64, k: K, v: V) -> (bool, Retired<K, V>) {
        match self.overwrite_if_present(h64, k, v) {
            Ok(retired) => (false, retired),
            Err((h64, k, v)) => self.insert_new(h64, k, v),
        }
    }

    /// 不 touch 读（只读借用面；指纹已算好，#251）。
    fn peek_prehashed(&self, h64: u64, k: &K) -> Option<&V> {
        let idx = self.lookup(h64, k)?;
        self.slots[idx as usize].value.as_ref()
    }

    /// 不 touch 写值面（「更新值不刷新 recency」语义的唯一入口；指纹已算好）。
    fn peek_mut_prehashed<Q>(&mut self, h64: u64, k: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
        Q: Eq + ?Sized,
    {
        let idx = self.lookup(h64, k)?;
        self.slots[idx as usize].value.as_mut()
    }

    /// touch 读 + 可变面（get=touch 语义的本体；指纹已算好）。
    fn get_mut_prehashed<Q>(&mut self, h64: u64, k: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
        Q: Eq + ?Sized,
    {
        let idx = self.lookup(h64, k)?;
        self.move_to_front(idx);
        self.slots[idx as usize].value.as_mut()
    }

    /// 摘除（返回值；不判过期不 touch——物理面；指纹已算好，零用户 `Hash`）。
    ///
    /// 返回 (值, 退休批)：arena 键进退休批，值交还调用方（#251：map 无键副本，
    /// 每键单所有权）。
    fn remove_prehashed<Q>(&mut self, h64: u64, k: &Q) -> (Option<V>, Retired<K, V>)
    where
        K: Borrow<Q>,
        Q: Eq + ?Sized,
    {
        let Some(idx) = self.lookup(h64, k) else {
            return (None, Retired::empty());
        };
        self.unlink(idx);
        let (key, value) = {
            let slot = &mut self.slots[idx as usize];
            (
                slot.key.take().expect(INV_LIVE),
                slot.value.take().expect(INV_LIVE),
            )
        };
        self.index_unlink(idx);
        self.free.push(idx);
        (
            Some(value),
            Retired {
                slot_key: Some(key),
                value: None,
            },
        )
    }

    /// 条件清扫：`keep` 返回 false 的条目回收（arena 序遍历，确定序）。
    /// 返回 (回收数, 退休批)：被回收条目的键值所有权全部进退休批。
    fn retain(&mut self, mut keep: impl FnMut(&K, &mut V) -> bool) -> (usize, Vec<Retired<K, V>>) {
        let mut purged = 0;
        let mut retired = Vec::new();
        for idx in 0..self.slots.len() {
            if self.slots[idx].key.is_none() {
                continue;
            }
            let keep_it = {
                let s = &mut self.slots[idx];
                keep(
                    s.key.as_ref().expect(INV_LIVE),
                    s.value.as_mut().expect(INV_LIVE),
                )
            };
            if !keep_it {
                let idx32 = idx as u32;
                self.unlink(idx32);
                let (key, value) = {
                    let slot = &mut self.slots[idx];
                    (
                        slot.key.take().expect(INV_LIVE),
                        slot.value.take().expect(INV_LIVE),
                    )
                };
                self.index_unlink(idx32);
                self.free.push(idx32);
                purged += 1;
                retired.push(Retired {
                    slot_key: Some(key),
                    value: Some(value),
                });
            }
        }
        (purged, retired)
    }

    /// recency 序迭代（最新→最旧；arena 链确定序）。
    fn iter(&self) -> impl Iterator<Item = (&K, &V)> + '_ {
        let mut idx = self.head;
        std::iter::from_fn(move || {
            if idx == NONE {
                return None;
            }
            let s = &self.slots[idx as usize];
            let item = (
                s.key.as_ref().expect(INV_LIVE),
                s.value.as_ref().expect(INV_LIVE),
            );
            idx = s.next;
            Some(item)
        })
    }
}

/// 精确 LRU 缓存：容量上界 + O(1) `get`/`insert`（索引 arena 双向链，零 unsafe）。
///
/// 构造签名类型强制「上限必填」（无默认无界构造，`memgov::BoundedRegistry`
/// 同款纪律）；满插入恒逐 LRU 尾（无 Reject 形——缓存的淘汰本来就是承诺）。
///
/// 并发面：单线程 `&mut self`，无内部锁；`&self` 共享面见 [`SyncLruCache`]。
///
/// 键 trait 边界（issue#82）：本面**无共享 mutex** ⇒ 不存在「用户代码在 cache
/// 锁内」问题；但 `K::Hash`/`K::Eq` 仍在**调用方栈上同步执行**（慢/panic/重入
/// 的后果由调用方自担，与锁无关）。读面返 `&V` ⇒ 无 `V::clone`（issue#83 的
/// 读侧限制只存在于共享面）。
#[derive(Debug)]
pub struct LruCache<K, V> {
    core: LruCore<K, V>,
}

impl<K: Eq + Hash + Clone, V> LruCache<K, V> {
    /// 构造。`cap == 0` 构造期 panic（恒满缓存必是 bug，fail-fast 同 memgov）。
    #[must_use]
    pub fn new(cap: usize) -> Self {
        Self {
            core: LruCore::new(cap),
        }
    }

    /// 插入/覆盖。已存在键=更新值+touch（len 不变，不触发淘汰）；
    /// 新键满=先逐 LRU 尾再插（被逐者静默丢弃，需要看见用 [`Self::pop_lru`]）。
    ///
    /// 任何路径不调 `K::clone`（#251 预哈希索引：`K::Hash` 在调用方栈上，
    /// arena 槽持唯一键所有权）。
    pub fn insert(&mut self, k: K, v: V) {
        let h64 = self.core.hash_query(&k);
        let (evicted, retired) = self.core.insert(h64, k, v);
        retired.retire();
        if evicted {
            embed_event!(
                debug,
                target: "skeleton::cache::evict",
                kind = "capacity",
                order = "lru_tail",
                len_at_evict = self.core.len().saturating_sub(1) as u64
            );
        }
    }

    /// 读（**touch**：命中刷新 recency，故需 `&mut self`）。只读共享场景用
    /// [`Self::peek`]。
    #[must_use]
    pub fn get(&mut self, k: &K) -> Option<&V> {
        let h64 = self.core.hash_query(k);
        self.core.get_mut_prehashed(h64, k).map(|v| &*v)
    }

    /// 读（不 touch，只读借用）。判定「在不在、值多少」而不扰动淘汰序。
    #[must_use]
    pub fn peek(&self, k: &K) -> Option<&V> {
        let h64 = self.core.hash_query(k);
        self.core.peek_prehashed(h64, k)
    }

    /// 可变读（**不 touch**：更新值不刷新 recency——该语义的显式面）。
    #[must_use]
    pub fn peek_mut(&mut self, k: &K) -> Option<&mut V> {
        let h64 = self.core.hash_query(k);
        self.core.peek_mut_prehashed(h64, k)
    }

    /// 物理存在判定（不 touch）。
    #[must_use]
    pub fn contains(&self, k: &K) -> bool {
        let h64 = self.core.hash_query(k);
        self.core.lookup(h64, k).is_some()
    }

    /// 摘除并返回值。
    #[must_use]
    pub fn remove(&mut self, k: &K) -> Option<V> {
        let h64 = self.core.hash_query(k);
        let (value, retired) = self.core.remove_prehashed(h64, k);
        retired.retire();
        value
    }

    /// 逐出 LRU 尾（最旧）并返回。
    #[must_use]
    pub fn pop_lru(&mut self) -> Option<(K, V)> {
        let (pair, retired) = self.core.pop_lru();
        retired.retire();
        pair
    }

    /// 当前条目数。
    #[must_use]
    pub fn len(&self) -> usize {
        self.core.len()
    }

    /// 空判定。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.core.len() == 0
    }

    /// 容量上界（构造期定，不变）。
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.core.capacity()
    }

    /// recency 序迭代（最新→最旧，确定序）。
    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> + '_ {
        self.core.iter()
    }
}

/// TTL 条目（TtlCache 内核值形）：过期时刻 + 值。
struct TtlEntry<V> {
    /// 过期时刻（单调面；`> now` 判活）。
    expires: Instant,
    value: V,
}

/// 带逐条 TTL 的 LRU 缓存：容量界 + 时钟注入（[`Clock`] 单调面）+ 惰性过期。
///
/// - `insert(k, v, ttl)`：expire-after-write（覆盖重置计时）；`ttl == 0` 与
///   `now + ttl` 溢出均构造期/调用期 panic（fail-closed：恒过期条目与不可
///   表达时刻必是调用方 bug，不静默）；
/// - 读面（get/peek/peek_mut）惰性过期：触碰即回收 + [`Self::expired`] 计数
///   （fail-visible）；`len()` 为物理条数（回收前僵尸占容，如实声明——
///   `purge_expired` 显式清扫 / 满插入自动清）；
/// - 满插入：先清过期（先过期先淘汰），仍满再逐 LRU 尾；
/// - 时钟只消费 `now_instant` 单调面（挂钟回拨结构性排除）。
///
/// 并发面：单线程 `&mut self`；`&self` 共享面见 [`SyncTtlCache`]。
///
/// 键 trait 边界（issue#82）：本面**无共享 mutex** ⇒ 不存在「用户代码在 cache
/// 锁内」问题；但 `K::Hash`/`K::Eq` 仍在**调用方栈上同步执行**（慢/panic/重入
/// 的后果由调用方自担，与锁无关）。读面返 `&V` ⇒ 无 `V::clone`（issue#83 的
/// 读侧限制只存在于共享面）。
pub struct TtlCache<K, V> {
    clock: Arc<dyn Clock>,
    core: LruCore<K, TtlEntry<V>>,
    expired: u64,
}

/// 手写 Debug：跳过时钟字段（`dyn Clock` 不可 Debug——注入件非状态），内容面
/// 按逻辑条目（recency 序，含僵尸）呈现。
impl<K: Eq + Hash + Clone + std::fmt::Debug, V: std::fmt::Debug> std::fmt::Debug
    for TtlCache<K, V>
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TtlCache")
            .field("len", &self.core.len())
            .field("capacity", &self.core.capacity())
            .field("expired", &self.expired)
            .field(
                "entries",
                &self
                    .core
                    .iter()
                    .map(|(k, e)| (k, &e.value))
                    .collect::<Vec<_>>(),
            )
            .finish()
    }
}

impl<K: Eq + Hash + Clone, V> TtlCache<K, V> {
    /// 构造。时钟注入（生产 [`skeleton::clock::SystemClock`]，测试
    /// [`skeleton::clock::MockClock`] 逐纳秒时间线）。`cap == 0` panic。
    #[must_use]
    pub fn new(clock: Arc<dyn Clock>, cap: usize) -> Self {
        Self {
            clock,
            core: LruCore::new(cap),
            expired: 0,
        }
    }

    /// 插入（逐条 TTL，expire-after-write）。覆盖已存在键=更新值+重置计时+
    /// touch，不触发淘汰。`ttl == 0` panic；`now + ttl` 溢出 panic（fail-closed）。
    pub fn insert(&mut self, k: K, v: V, ttl: Duration) {
        assert!(
            !ttl.is_zero(),
            "TtlCache::insert: ttl == 0 是恒过期条目（调用方 bug，fail-fast）"
        );
        let now = self.clock.now_instant();
        let expires = now.checked_add(ttl).expect(
            "TtlCache::insert: now + ttl 溢出 Instant 表示范围（fail-closed，clock armor 同款）",
        );
        let h64 = self.core.hash_query(&k);
        let mut purged = 0usize;
        let mut evicted = false;
        if self.core.lookup(h64, &k).is_none() && self.core.len() >= self.core.capacity() {
            // 双界拍板：先过期先淘汰（单次 now 快照判定，确定性），仍满再逐 LRU 尾。
            let now = self.clock.now_instant();
            let (count, purge_retired) = self.core.retain(|_, e| e.expires > now);
            purged = count;
            self.expired += purged as u64;
            if self.core.len() >= self.core.capacity() {
                // 被逐者恒 LRU 尾；退休批先析构，事件在整次插入收尾后才发。
                let retired = self.core.evict_tail();
                evicted = true;
                retired.retire();
            }
            drop(purge_retired);
        }
        let (_, retired) = self.core.insert(h64, k, TtlEntry { expires, value: v });
        retired.retire();
        // 埋点在**收尾提交之后**（issue#203）：诊断 panic/阻塞不得切断一次插入的
        // 中间提交（旧值已逐、新值未插）。零僵尸路径由容量淘汰事件承载。
        if purged > 0 {
            embed_event!(
                debug,
                target: "skeleton::cache::evict",
                kind = "ttl_sweep",
                zombies = purged as u64
            );
        }
        if evicted {
            embed_event!(
                debug,
                target: "skeleton::cache::evict",
                kind = "capacity",
                order = "lru_tail",
                len_at_evict = self.core.len().saturating_sub(1) as u64
            );
        }
    }

    /// 读（touch + 惰性过期）。过期触碰即回收并计入 [`Self::expired`]。
    #[must_use]
    pub fn get(&mut self, k: &K) -> Option<&V> {
        let now = self.clock.now_instant();
        if self.expire_if_due(k, now) {
            return None;
        }
        let h64 = self.core.hash_query(k);
        self.core.get_mut_prehashed(h64, k).map(|e| &e.value)
    }

    /// 读（不 touch + 惰性过期；需 `&mut self`：过期回收是突变）。
    #[must_use]
    pub fn peek(&mut self, k: &K) -> Option<&V> {
        let now = self.clock.now_instant();
        if self.expire_if_due(k, now) {
            return None;
        }
        let h64 = self.core.hash_query(k);
        self.core.peek_prehashed(h64, k).map(|e| &e.value)
    }

    /// 可变读（不 touch + 惰性过期）。
    #[must_use]
    pub fn peek_mut(&mut self, k: &K) -> Option<&mut V> {
        let now = self.clock.now_instant();
        if self.expire_if_due(k, now) {
            return None;
        }
        let h64 = self.core.hash_query(k);
        self.core.peek_mut_prehashed(h64, k).map(|e| &mut e.value)
    }

    /// 物理存在判定（**含僵尸**：过期未回收条目也算在——不 touch 不判定过期，
    /// 纯索引查询）。活性判定走 [`Self::peek`]。
    #[must_use]
    pub fn contains(&self, k: &K) -> bool {
        let h64 = self.core.hash_query(k);
        self.core.lookup(h64, k).is_some()
    }

    /// 摘除并返回值（物理面：不判过期）。
    #[must_use]
    pub fn remove(&mut self, k: &K) -> Option<V> {
        let h64 = self.core.hash_query(k);
        let (value, retired) = self.core.remove_prehashed(h64, k);
        retired.retire();
        value.map(|e| e.value)
    }

    /// 逐出 LRU 尾（最旧；**物理面**：不判过期——过期与否不影响逐出序）。
    #[must_use]
    pub fn pop_lru(&mut self) -> Option<(K, V)> {
        let (pair, retired) = self.core.pop_lru();
        retired.retire();
        pair.map(|(k, e)| (k, e.value))
    }

    /// 显式清扫全部过期条目（arena 序确定遍历；单次 now 快照判定）。
    /// 返回回收数，计入 [`Self::expired`]。
    pub fn purge_expired(&mut self) -> usize {
        let now = self.clock.now_instant();
        let (n, retired) = self.core.retain(|_, e| e.expires > now);
        drop(retired);
        self.expired += n as u64;
        // 埋点「purge」：显式清扫动作 info（回收数/残留）。
        embed_event!(
            info,
            target: "skeleton::cache::purge",
            purged = n as u64,
            len_after = self.core.len() as u64
        );
        n
    }

    /// 累计惰性过期回收数（fail-visible：过期不是静默 None）。
    #[must_use]
    pub fn expired(&self) -> u64 {
        self.expired
    }

    /// 物理条数（**含僵尸**——惰性过期语义下如实声明；活性面用读族 API）。
    #[must_use]
    pub fn len(&self) -> usize {
        self.core.len()
    }

    /// 空判定（物理面）。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.core.len() == 0
    }

    /// 容量上界（构造期定，不变）。
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.core.capacity()
    }

    /// recency 序迭代（最新→最旧；**含僵尸**，无副作用面）。
    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> + '_ {
        self.core.iter().map(|(k, e)| (k, &e.value))
    }

    /// 惰性过期判定：到期则回收+计数，返回是否回收（满插入自动清共用）。
    fn expire_if_due(&mut self, k: &K, now: Instant) -> bool {
        let h64 = self.core.hash_query(k);
        let due = matches!(self.core.peek_mut_prehashed(h64, k), Some(e) if e.expires <= now);
        if due {
            let (value, mut retired) = self.core.remove_prehashed(h64, k);
            // 值（含用户 V）一并进退休批 ⇒ 析构时机归调用方（issue#71）。
            retired.value = value;
            retired.retire();
            self.expired += 1;
            // 埋点「TTL 过期驱逐（惰性单条）」：退休析构与计数已在上面完成，事件
            // 不改写任何缓存状态；指纹省略（状态变更后不再跑用户 `K::hash`）。
            embed_event!(
                debug,
                target: "skeleton::cache::evict",
                kind = "ttl",
                expired_total = self.expired
            );
        }
        due
    }
}

/// 并发 LRU 缓存（[`LruCache`] 的 `&self` 共享面）：内部 `Mutex<LruCore>` 短
/// 临界区 + 单一原子计数出处，语义与单线程版逐字一致，仅两处并发面必然差异：
///
/// - **取值返 owned**（`V: Clone`）：`&V` 引用不可跨越锁边界——守卫外泄等于把
///   全局锁交到调用方手里（非重入锁自锁死 + 临界区失控），moka 同款约定；
///   同理 `iter`/`peek_mut` 引用面不设（诊断面走 [`Debug`] 结构摘要面，
///   不含条目）。**该 `V::clone`
///   在锁内执行**（见下节「锁内用户代码契约」，issue#83）；
/// - **析构在锁外**（issue#71）：就**退休面**而言临界区内只做簿记与所有权转移
///   ——被覆盖/被淘汰/被摘除的键值所有权在**解锁之后**才析构（用户 `K::drop`/
///   `V::drop` 可能很慢、可能重入、可能 panic：跑在锁内 = 重入析构自锁死 +
///   析构 panic 投毒 cache）。**本条只覆盖析构**——锁内仍跑键 `Eq` 与读侧
///   `V::clone`（见下节「锁内用户代码契约」）；
/// - **poison = fail-fast panic 带因**（拍板）：**临界区内的内部簿记** panic
///   （不变量破坏）后 LRU 链可能已破，`into_inner` 静默续跑 = 破链读写放大，禁
///   （与 logx 的 `into_inner` 先例区分——cache 不变量耦合度高）；用户析构 panic
///   发生在解锁之后 ⇒ **不投毒**（用户代码的锅不牵连 cache 不变量）。
///
/// # 锁内用户代码契约（issue#82/#83/#251）
///
/// #251 预哈希索引把**键 `Hash` 全部移出锁**（查询指纹在取锁前算好；删除
/// 路径消费槽存指纹，零用户 `Hash`），`K::clone` 路径随之消失（map 不再存
/// 键副本）。共享面仍在内部 mutex 下执行的用户代码只剩两类：
///
/// - **键 `Eq` 在锁内**（issue#82 剩余面）：指纹相等候选槽上的全键比较
///   `K::Eq`/`Q::Eq`（`Borrow<Q>` 路径）⇒ 必须**快、不 panic、不得重入同一
///   个缓存**（重入 = 非重入 mutex 自死锁；panic = 投毒锁 ⇒ 后续访问全部
///   fail-fast）。
/// - **读路径 `V::clone` 在锁内**（issue#83）：[`Self::get`] 与 [`Self::peek`]
///   返 owned 值 ⇒ `V::clone` **在内部 mutex 下执行** ⇒ 值实现必须**快、
///   不 panic、不得重入同一个缓存**。Arc 化移锁外已评估并否决（与 remove/
///   pop_lru「移动出 owned V、不需 Clone」契约冲突，详见模块文档）。
/// - **遥测不在锁内**（issue#203）：淘汰/过期/purge 事件在**解锁且退休批已
///   析构之后**才发（锁内只收集计数与决策布尔）⇒ 订阅者可重入、可 panic、可
///   阻塞，均不牵连缓存不变量。
/// - **既有 API 属性未被改动**：[`Self::remove`]/[`Self::pop_lru`] 仍**移动出
///   owned `V`**、**不需要 `V: Clone`**；只有返回 owned 值的 `get`/`peek`
///   要求 `V: Clone`。`K: Clone` bound 保留（clone 路径已消失；移除属 API
///   放宽，留待破坏性窗口）。
/// - **Debug 不在锁内执行用户代码**（issue#294）：[`Debug`] 是结构摘要面
///   （len/capacity/计数器，不含条目）——`try_lock` 争用打 `<locked>`、
///   poison 打 `<poisoned>`，不阻塞、不自锁 ⇒ 用户 Debug 代码不进临界区
///   （derive 时代未争用臂会在锁内跑槽内键值 Debug，用户 Debug panic 即
///   投毒；该面已消除）。
///
/// 计数：命中（get 触碰命中）/淘汰（满插逐尾）各一个 `AtomicU64` 单点，锁内
/// 无第二套计数；`Relaxed` 序（诊断面，等价性断言由线程 join 同步保证，见
/// c4v 测试）。淘汰口径：容量满插自动逐出才计；`remove`/`pop_lru` 是显式
/// 物理面，不计。
///
/// 无后台维护线程（moka v0.12 头号变更即删后台线程——不可控调度面与确定性
/// 测试冲突）；TTL 惰性过期语义见 [`SyncTtlCache`]。
///
/// ponytail: 全局单 Mutex 起步（读共享写短临界区）；命中率证据出现再分片
///（dashmap/moka 分面路线），不预造。
///
/// [`Debug`] 为**结构摘要面**（issue#294）：只输出 len/capacity/计数器，
/// 不格式化条目——Debug 路径零用户 `K::Debug`/`V::Debug` 进临界区。
pub struct SyncLruCache<K, V> {
    /// 指纹种子（与内核同一份，#251）：放锁外供「取锁前算查询指纹」。
    seed: u64,
    core: Mutex<LruCore<K, V>>,
    hits: AtomicU64,
    evictions: AtomicU64,
}

/// 手写 Debug（issue#294 结构摘要面）：`try_lock` 对齐 std `Mutex::fmt`
/// 语义——未争用时锁内只读 len/capacity 两个整数（零用户代码），争用打
/// `<locked>`、poison 打 `<poisoned>`，不阻塞、不自锁、不因 poison panic。
/// （`K` bounds 系内核 `len`/`capacity` 所在 impl 块的域约束，非 Debug 面
/// 要求；相对旧 derive 仍严格放宽——`K`/`V` 不再需要 `Debug`。）
impl<K: Eq + Hash + Clone, V> std::fmt::Debug for SyncLruCache<K, V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut s = f.debug_struct("SyncLruCache");
        match self.core.try_lock() {
            Ok(g) => {
                s.field("len", &g.len());
                s.field("capacity", &g.capacity());
            }
            Err(std::sync::TryLockError::Poisoned(_)) => {
                s.field("core", &"<poisoned>");
            }
            Err(std::sync::TryLockError::WouldBlock) => {
                s.field("core", &"<locked>");
            }
        }
        s.field("hits", &self.hits.load(Ordering::Relaxed));
        s.field("evictions", &self.evictions.load(Ordering::Relaxed));
        s.finish()
    }
}

impl<K: Eq + Hash + Clone, V> SyncLruCache<K, V> {
    /// 构造。`cap == 0` 构造期 panic（同 [`LruCache::new`]）。
    #[must_use]
    pub fn new(cap: usize) -> Self {
        let seed = fresh_seed();
        Self {
            seed,
            core: Mutex::new(LruCore::with_seed(cap, seed)),
            hits: AtomicU64::new(0),
            evictions: AtomicU64::new(0),
        }
    }

    /// 锁入口：poison 即 panic 带因（fail-fast，见类型文档）。
    fn lock_core(&self) -> MutexGuard<'_, LruCore<K, V>> {
        self.core.lock().unwrap_or_else(|e| {
            panic!(
                "SyncLruCache: 内部锁已 poison（持锁 panic 后 LRU 链不变量可能已破，禁静默续跑）: {e}"
            )
        })
    }

    /// 插入/覆盖。已存在键=更新值+touch（不触发淘汰）；新键满=先逐 LRU 尾
    /// 再插（计入 [`Self::evictions`]）。
    ///
    /// 临界区内只做簿记与所有权转移：被覆盖/被淘汰的键值所有权在**解锁之后**
    /// 才析构（用户 `K::drop`/`V::drop` 不在 cache 锁内跑，issue#71）。
    ///
    /// **单临界区直插（#251）**：`K::Hash` 在取锁前完成（预哈希索引），map 不
    /// 再存键副本 ⇒ 两阶段插入（issue#80）随之删除——**任何路径不调
    /// `K::clone`**，插入线性化点 = 临界区内判定通过那一刻。锁内仍会执行键的
    /// `Eq`（指纹命中候选）与读路径的 `V::clone` ⇒ 见类型文档「锁内用户代码
    /// 契约」（issue#82/#83）。
    pub fn insert(&self, k: K, v: V) {
        // 用户 `K::Hash` 在**取锁前**执行（调用方线程栈上，多线程天然并行——
        // #251：昂贵 Hash 不再串行化全体缓存用户）。
        let h64 = hash_with_seed(self.seed, &k);
        let (evicted, retired) = {
            let mut g = self.lock_core();
            g.insert(h64, k, v)
        };
        retired.retire();
        if evicted {
            self.evictions.fetch_add(1, Ordering::Relaxed);
            // No key fingerprint here: invoking user Hash for diagnostics would
            // add another arbitrary callback after the state transition.
            embed_event!(
                debug,
                target: "skeleton::cache::evict",
                kind = "capacity",
                order = "lru_tail",
                len_at_evict = self.capacity().saturating_sub(1) as u64
            );
        }
    }

    /// 读（**touch**：命中刷新 recency 并计入 [`Self::hits`]）。返 owned
    ///（引用不可跨锁，moka 同款）；不扰动淘汰序的读面用 [`Self::peek`]。
    ///
    /// ⚠️ 键 `Hash` 在**锁外**（#251：取锁前算指纹）；锁内用户代码（issue#83）
    /// 只剩 `V::clone` 与键 `Eq`（指纹命中候选）⇒ `V` 与 `K`/`Q` 的实现必须
    /// 快、不 panic、不得重入同一个缓存。
    pub fn get(&self, k: &K) -> Option<V>
    where
        V: Clone,
    {
        let h64 = hash_with_seed(self.seed, k);
        let mut g = self.lock_core();
        let hit = g.get_mut_prehashed(h64, k).map(|v| v.clone());
        if hit.is_some() {
            self.hits.fetch_add(1, Ordering::Relaxed);
        }
        hit
    }

    /// 读（不 touch、不计数，纯读面）。
    ///
    /// ⚠️ 键 `Hash` 在**锁外**（#251）；锁内用户代码只剩 `V::clone` 与键 `Eq`
    ///（指纹命中候选）⇒ 必须快、不 panic、不得重入同一个缓存。
    #[must_use]
    pub fn peek(&self, k: &K) -> Option<V>
    where
        V: Clone,
    {
        let h64 = hash_with_seed(self.seed, k);
        self.lock_core().peek_prehashed(h64, k).cloned()
    }

    /// 物理存在判定（不 touch）。
    #[must_use]
    pub fn contains(&self, k: &K) -> bool {
        let h64 = hash_with_seed(self.seed, k);
        self.lock_core().lookup(h64, k).is_some()
    }

    /// 摘除并返回值。
    ///
    /// 摘除的键所有权在**解锁之后**才析构（issue#71）；值交还调用方。键
    /// `Hash` 在锁外（#251），删除路径消费槽存指纹（零用户 `Hash`）。
    #[must_use]
    pub fn remove(&self, k: &K) -> Option<V> {
        let h64 = hash_with_seed(self.seed, k);
        let (value, retired) = {
            let mut g = self.lock_core();
            g.remove_prehashed(h64, k)
        };
        retired.retire();
        value
    }

    /// 逐出 LRU 尾（最旧）并返回。
    ///
    /// map 侧键副本在**解锁之后**才析构（issue#71）；键值对交还调用方。
    #[must_use]
    pub fn pop_lru(&self) -> Option<(K, V)> {
        let (pair, retired) = {
            let mut g = self.lock_core();
            g.pop_lru()
        };
        retired.retire();
        pair
    }

    /// 当前条目数。
    #[must_use]
    pub fn len(&self) -> usize {
        self.lock_core().len()
    }

    /// 空判定。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.lock_core().len() == 0
    }

    /// 容量上界（构造期定，不变）。
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.lock_core().capacity()
    }

    /// 累计命中数（get 触碰命中；peek/contains 不计）。
    #[must_use]
    pub fn hits(&self) -> u64 {
        self.hits.load(Ordering::Relaxed)
    }

    /// 累计容量淘汰数（满插逐尾才计；显式 remove/pop_lru 不计）。
    #[must_use]
    pub fn evictions(&self) -> u64 {
        self.evictions.load(Ordering::Relaxed)
    }
}

/// 并发 TTL 缓存（[`TtlCache`] 的 `&self` 共享面）：内部 `Mutex<LruCore>` 短
/// 临界区 + 单一原子计数，语义与单线程版逐字一致（get=touch、peek 不 touch、
/// 惰性过期 fail-visible、满插先清过期再逐 LRU 尾、无后台维护线程）。差异面
/// 同 [`SyncLruCache`]：取值返 owned（`V: Clone`）、引用迭代面不设、poison
/// fail-fast panic 带因；[`Self::expired`] 惰性/清扫计数、[`Self::evictions`]
/// 满插逐尾计数均为原子单点（锁内无第二套）。
///
/// 调用期校验（`ttl == 0`、`now + ttl` 溢出）在**取锁前**完成：调用方 bug 的
/// fail-closed 不触碰内部不变量，panic 后缓存照常可用（与临界区内内部簿记
/// panic 的 poison 面相区分）。
///
/// 析构在锁外（issue#71，同 [`SyncLruCache`]）：就**退休面**而言临界区内只做簿记
/// 与所有权转移，被清扫/被淘汰/被摘除的键值所有权在解锁之后才析构（用户析构
/// panic 不投毒 cache）。**本条只覆盖析构**——锁内仍跑键 `Eq` 与读侧
/// `V::clone`（见下节「锁内用户代码契约」）。
///
/// # 注入 Clock 在锁外（issue#101）与键 Hash 在锁外（#251）
///
/// 全部 `Clock::now_instant` 调用都在 cache mutex **之外**取样——含满插清扫
/// 所用的时间快照（取锁**前**读取，锁内只消费该不可变值）；#251 起查询键
/// 指纹也在取锁前算好（预哈希索引）。用户 `Clock` 实现与键 `Hash` 因此都不
/// 会在这把锁下执行。三类边界**分开记**，勿互相误读：
///
/// - **`Clock` 与键 `Hash` 在锁外**（本条 + #251）：注入时钟/键哈希实现无需
///   了解本类型的私有锁序；删除路径消费槽存指纹，零用户 `Hash`；
/// - **键 `Eq` 仍在锁内**（issue#82 剩余面：指纹相等候选上的全键比较）；
/// - **读路径 `V::clone` 仍在锁内**（issue#83；Arc 化否决记录见模块文档）。
///
/// # 锁内用户代码契约（issue#82/#83/#251）
///
/// #251 预哈希索引把**键 `Hash` 全部移出锁**、`K::clone` 路径消失（map 不再
/// 存键副本，两阶段插入随之删除）——共享面仍在内部 mutex 下执行的用户代码：
///
/// - **键 `Eq` 在锁内**（issue#82 剩余面）：指纹相等候选槽上的全键比较
///   `K::Eq`/`Q::Eq`（`Borrow<Q>` 路径，由调用方控制）⇒ 键实现必须**快、
///   不 panic、不得重入同一个缓存**（重入 = 非重入 mutex 自死锁；panic =
///   投毒锁 ⇒ 后续访问全部 fail-fast）。
/// - **读路径 `V::clone` 在锁内**（issue#83）：[`Self::get`]（过期检查 + LRU
///   touch 之后 `e.value.clone()`）与 [`Self::peek`]（过期检查之后
///   `e.value.clone()`）返 owned 值 ⇒ `V::clone` **在内部 mutex 下执行** ⇒ 值
///   实现必须**快、不 panic、不得重入同一个缓存**。
/// - **遥测不在锁内**（issue#203）：淘汰/过期/purge 事件在**解锁且退休批已
///   析构之后**才发（锁内只收集计数与决策布尔）⇒ 订阅者可重入、可 panic、可
///   阻塞，均不牵连缓存不变量。
/// - **既有 API 属性未被改动**：[`Self::remove`]/[`Self::pop_lru`] 仍**移动出
///   owned `V`**、**不需要 `V: Clone`**；只有返回 owned 值的 `get`/`peek`
///   要求 `V: Clone`。`K: Clone` bound 保留（clone 路径已消失；移除属 API
///   放宽，留待破坏性窗口）。
/// - **Debug 不在锁内执行用户代码**（issue#294）：[`Debug`] 是结构摘要面
///   （len/capacity/计数器，不含条目；条目视图只在无锁单线程
///   [`TtlCache`]）——`try_lock` 争用打 `<locked>`、poison 打 `<poisoned>`，
///   不阻塞、不自锁 ⇒ 用户 Debug 代码不进临界区（旧版锁内收集条目呈现，
///   用户 Debug panic 即投毒；该面已消除）。
pub struct SyncTtlCache<K, V> {
    clock: Arc<dyn Clock>,
    /// 指纹种子（与内核同一份，#251）：放锁外供「取锁前算查询指纹」。
    seed: u64,
    core: Mutex<LruCore<K, TtlEntry<V>>>,
    expired: AtomicU64,
    hits: AtomicU64,
    evictions: AtomicU64,
}

/// 手写 Debug（issue#294 结构摘要面）：跳过时钟字段（`dyn Clock` 不可
/// Debug——注入件非状态），只输出 len/capacity/计数器，不格式化条目 ⇒
/// Debug 路径零用户 `K::Debug`/`V::Debug` 进临界区（旧版在锁内收集全部
/// 条目，用户 Debug panic 即投毒；该面已消除，条目视图只在无锁单线程
/// [`TtlCache`]）。`try_lock` 对齐 std `Mutex::fmt` 语义：争用打
/// `<locked>`、poison 打 `<poisoned>`，不阻塞、不自锁、不因 poison panic。
/// （`K` bounds 系内核 `len`/`capacity` 所在 impl 块的域约束，非 Debug 面
/// 要求；相对旧 derive 仍严格放宽——`K`/`V` 不再需要 `Debug`。）
impl<K: Eq + Hash + Clone, V> std::fmt::Debug for SyncTtlCache<K, V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut s = f.debug_struct("SyncTtlCache");
        match self.core.try_lock() {
            Ok(g) => {
                s.field("len", &g.len());
                s.field("capacity", &g.capacity());
            }
            Err(std::sync::TryLockError::Poisoned(_)) => {
                s.field("core", &"<poisoned>");
            }
            Err(std::sync::TryLockError::WouldBlock) => {
                s.field("core", &"<locked>");
            }
        }
        s.field("expired", &self.expired.load(Ordering::Relaxed));
        s.field("hits", &self.hits.load(Ordering::Relaxed));
        s.field("evictions", &self.evictions.load(Ordering::Relaxed));
        s.finish()
    }
}

impl<K: Eq + Hash + Clone, V> SyncTtlCache<K, V> {
    /// 构造。时钟注入同 [`TtlCache::new`]（生产 [`skeleton::clock::SystemClock`]，
    /// 测试 [`skeleton::clock::MockClock`]）。`cap == 0` panic。
    #[must_use]
    pub fn new(clock: Arc<dyn Clock>, cap: usize) -> Self {
        let seed = fresh_seed();
        Self {
            clock,
            seed,
            core: Mutex::new(LruCore::with_seed(cap, seed)),
            expired: AtomicU64::new(0),
            hits: AtomicU64::new(0),
            evictions: AtomicU64::new(0),
        }
    }

    /// 锁入口：poison 即 panic 带因（fail-fast，见类型文档）。
    fn lock_core(&self) -> MutexGuard<'_, LruCore<K, TtlEntry<V>>> {
        self.core.lock().unwrap_or_else(|e| {
            panic!(
                "SyncTtlCache: 内部锁已 poison（持锁 panic 后 LRU 链不变量可能已破，禁静默续跑）: {e}"
            )
        })
    }

    /// 插入（逐条 TTL，expire-after-write）。覆盖已存在键=更新值+重置计时+
    /// touch，不触发淘汰。`ttl == 0` panic、`now + ttl` 溢出 panic（fail-closed，
    /// 取锁前校验——不投毒）。新键满插：先清过期（计入 [`Self::expired`]），
    /// 仍满逐 LRU 尾（计入 [`Self::evictions`]）。
    ///
    /// 临界区内只做簿记与所有权转移：被清扫/被淘汰/被覆盖的键值所有权在
    /// **解锁之后**才析构（issue#71）。
    ///
    /// **单临界区直插（#251）**：`K::Hash` 在取锁前完成（预哈希索引），map 不
    /// 再存键副本 ⇒ 两阶段插入（issue#80）随之删除——**任何路径不调
    /// `K::clone`**；竞态（键在判定后被他人插入）由内核 `insert` 的覆盖路径
    /// 兜底（未被采用的传入键解锁后析构）。锁内仍会执行键的 `Eq`（指纹命中
    /// 候选）与读路径的 `V::clone` ⇒ 见类型文档「锁内用户代码契约」。
    ///
    /// **注入 `Clock` 在锁外**（issue#101）：两次取样都在 cache mutex 之外——
    /// 第一次算 `expires`，第二次是满插清扫用的不可变时间快照（均在**取锁前**
    /// 读取，锁内不再调 `Clock`）。自定义 `Clock` 因此可在 `now_instant` 内重入
    /// 本缓存而不自锁、panic 也不投毒；快照 = 本次插入尝试开始的时刻，取样与
    /// 拿锁之间刚过期的条目留到下次惰性访问/清扫。
    pub fn insert(&self, k: K, v: V, ttl: Duration) {
        assert!(
            !ttl.is_zero(),
            "TtlCache::insert: ttl == 0 是恒过期条目（调用方 bug，fail-fast）"
        );
        let now = self.clock.now_instant();
        let expires = now.checked_add(ttl).expect(
            "TtlCache::insert: now + ttl 溢出 Instant 表示范围（fail-closed，clock armor 同款）",
        );
        // 用户 `K::Hash`（#251）与注入 `Clock` 的第二次取样（issue#101）都在
        // **取锁前**：临界区内只消费不可变值，用户代码不在 cache mutex 下执行
        //（锁内重入会自锁，panic 会投毒）。快照 = 本次插入尝试开始的时刻：取样
        // 与拿锁之间刚过期的条目留到下次惰性访问/清扫（惰性 TTL 语义）。
        let h64 = hash_with_seed(self.seed, &k);
        let purge_now = self.clock.now_instant();
        let (purge_retired, evict_retired, insert_retired, purged, evicted) = {
            let mut g = self.lock_core();
            let mut purge_retired = Vec::new();
            let mut evict_retired = Retired::empty();
            let mut purged = 0usize;
            let mut evicted = false;
            if g.lookup(h64, &k).is_none() && g.len() >= g.capacity() {
                // 双界拍板：先过期先淘汰（单次锁外 now 快照判定，确定性），仍满再逐 LRU 尾。
                let (count, retired) = g.retain(|_, e| e.expires > purge_now);
                purged = count;
                purge_retired = retired;
                self.expired.fetch_add(purged as u64, Ordering::Relaxed);
                if g.len() >= g.capacity() {
                    // 容量淘汰只记录决策；subscriber 在解锁与退休析构后调用。
                    evict_retired = g.evict_tail();
                    evicted = true;
                    self.evictions.fetch_add(1, Ordering::Relaxed);
                }
            }
            // 竞态落败（键刚被他人插入）⇒ 内核走普通覆盖路径，未被采用的候选
            // 键**解锁后**才析构。
            let (_, retired) = g.insert(h64, k, TtlEntry { expires, value: v });
            (purge_retired, evict_retired, retired, purged, evicted)
        };
        drop(purge_retired);
        evict_retired.retire();
        insert_retired.retire();
        if purged > 0 {
            embed_event!(
                debug,
                target: "skeleton::cache::evict",
                kind = "ttl_sweep",
                zombies = purged as u64
            );
        }
        if evicted {
            embed_event!(
                debug,
                target: "skeleton::cache::evict",
                kind = "capacity",
                order = "lru_tail",
                // 淘汰发生在「恰满」时 ⇒ 驱逐后残留 = cap - 1；不在锁内留一个
                // 只喂事件字段的局部变量（feature 关时它没有读者）。
                len_at_evict = self.capacity().saturating_sub(1) as u64
            );
        }
    }

    /// 读（touch + 惰性过期 + 命中计数）。过期条目按 miss（不计命中）。
    ///
    /// 借用键面（`K: Borrow<Q>`）：`K = String` 时可直接用 `&str` 查，热路径
    /// 零分配（`HashMap::get` 的借用查询不透支键类型）。
    ///
    /// 过期回收的键值所有权在**解锁之后**才析构（issue#71）。
    ///
    /// ⚠️ 键 `Hash` 在**锁外**（#251：取锁前算指纹）；锁内用户代码（issue#83）
    /// 只剩过期检查 + LRU touch 之后的 `V::clone`（`e.value.clone()`）与键
    /// `Eq`（指纹命中候选；借用键面 `Q::Eq` 由调用方控制）⇒ `V` 与 `K`/`Q` 的
    /// 实现必须快、不 panic、不得重入同一个缓存。
    pub fn get<Q>(&self, k: &Q) -> Option<V>
    where
        V: Clone,
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let h64 = hash_with_seed(self.seed, k);
        let now = self.clock.now_instant();
        let (hit, retired, due) = {
            let mut g = self.lock_core();
            let (due, retired) = Self::expire_if_due(&mut g, &self.expired, h64, k, now);
            if due {
                (None, retired, true)
            } else {
                let hit = g.get_mut_prehashed(h64, k).map(|e| e.value.clone());
                if hit.is_some() {
                    self.hits.fetch_add(1, Ordering::Relaxed);
                }
                (hit, retired, false)
            }
        };
        retired.retire();
        if due {
            embed_event!(
                debug,
                target: "skeleton::cache::evict",
                kind = "ttl",
                expired_total = self.expired.load(Ordering::Relaxed)
            );
        }
        hit
    }

    /// 读（不 touch + 惰性过期；无命中计数——纯读面）。
    ///
    /// 过期回收的键值所有权在**解锁之后**才析构（issue#71）。
    ///
    /// ⚠️ 键 `Hash` 在**锁外**（#251）；锁内用户代码只剩过期检查之后的
    /// `V::clone`（`e.value.clone()`）与键 `Eq`（指纹命中候选）⇒ `V` 与 `K` 的
    /// 实现必须快、不 panic、不得重入同一个缓存。
    #[must_use]
    pub fn peek(&self, k: &K) -> Option<V>
    where
        V: Clone,
    {
        let h64 = hash_with_seed(self.seed, k);
        let now = self.clock.now_instant();
        let (hit, retired, due) = {
            let mut g = self.lock_core();
            let (due, retired) = Self::expire_if_due(&mut g, &self.expired, h64, k, now);
            if due {
                (None, retired, true)
            } else {
                (
                    g.peek_prehashed(h64, k).map(|e| e.value.clone()),
                    retired,
                    false,
                )
            }
        };
        retired.retire();
        if due {
            embed_event!(
                debug,
                target: "skeleton::cache::evict",
                kind = "ttl",
                expired_total = self.expired.load(Ordering::Relaxed)
            );
        }
        hit
    }

    /// 物理存在判定（**含僵尸**：过期未回收条目也算在——不 touch 不判定过期）。
    /// 活性判定走 [`Self::peek`]。键 `Hash` 在锁外（#251）。
    #[must_use]
    pub fn contains(&self, k: &K) -> bool {
        let h64 = hash_with_seed(self.seed, k);
        self.lock_core().lookup(h64, k).is_some()
    }

    /// 摘除并返回值（物理面：不判过期）。
    ///
    /// 摘除的键所有权在**解锁之后**才析构（issue#71）。键 `Hash` 在锁外（#251），
    /// 删除路径消费槽存指纹（零用户 `Hash`）。
    #[must_use]
    pub fn remove(&self, k: &K) -> Option<V> {
        let h64 = hash_with_seed(self.seed, k);
        let (value, retired) = {
            let mut g = self.lock_core();
            g.remove_prehashed(h64, k)
        };
        retired.retire();
        value.map(|e| e.value)
    }

    /// 逐出 LRU 尾（最旧；**物理面**：不判过期）。
    ///
    /// map 侧键副本在**解锁之后**才析构（issue#71）。
    #[must_use]
    pub fn pop_lru(&self) -> Option<(K, V)> {
        let (pair, retired) = {
            let mut g = self.lock_core();
            g.pop_lru()
        };
        retired.retire();
        pair.map(|(k, e)| (k, e.value))
    }

    /// 显式清扫全部过期条目（arena 序确定遍历；单次 now 快照判定）。
    /// 返回回收数，计入 [`Self::expired`]。
    ///
    /// 被回收条目的键值所有权在**解锁之后**才析构（issue#71）。
    pub fn purge_expired(&self) -> usize {
        let now = self.clock.now_instant();
        let (n, retired) = {
            let mut g = self.lock_core();
            let (n, retired) = g.retain(|_, e| e.expires > now);
            self.expired.fetch_add(n as u64, Ordering::Relaxed);
            (n, retired)
        };
        drop(retired);
        // 埋点「purge」：退休析构之后、锁外才发；`len_after` 取发送时刻的快照
        // （显式清扫是冷路径，不为一个诊断字段在锁内多留状态）。
        embed_event!(
            info,
            target: "skeleton::cache::purge",
            purged = n as u64,
            len_after = self.len() as u64
        );
        n
    }

    /// 累计惰性/清扫过期回收数（fail-visible：过期不是静默 None）。
    #[must_use]
    pub fn expired(&self) -> u64 {
        self.expired.load(Ordering::Relaxed)
    }

    /// 物理条数（**含僵尸**——惰性过期语义下如实声明；活性面用读族 API）。
    #[must_use]
    pub fn len(&self) -> usize {
        self.lock_core().len()
    }

    /// 空判定（物理面）。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.lock_core().len() == 0
    }

    /// 容量上界（构造期定，不变）。
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.lock_core().capacity()
    }

    /// 累计命中数（get 触碰命中；过期触碰按 miss 不计；peek/contains 不计）。
    #[must_use]
    pub fn hits(&self) -> u64 {
        self.hits.load(Ordering::Relaxed)
    }

    /// 累计容量淘汰数（满插逐尾才计；显式 remove/pop_lru 不计）。
    #[must_use]
    pub fn evictions(&self) -> u64 {
        self.evictions.load(Ordering::Relaxed)
    }

    /// 惰性过期判定（语义同单线程版 [`TtlCache`]）：到期则回收+计数，返回
    /// 是否回收。计数走 [`AtomicU64`] 单点（free fn 形：guard 与计数分属
    /// 结构体字段，借参避免跨字段借用冲突）。指纹已算好（零用户 `Hash`，#251）。
    ///
    /// 返回 (是否回收, 退休批)：被回收条目的键值所有权交还调用方，由共享面
    /// 在**解锁之后**才析构（issue#71）。
    fn expire_if_due<Q>(
        g: &mut LruCore<K, TtlEntry<V>>,
        expired: &AtomicU64,
        h64: u64,
        k: &Q,
        now: Instant,
    ) -> (bool, Retired<K, TtlEntry<V>>)
    where
        K: Borrow<Q>,
        Q: Eq + ?Sized,
    {
        let due = matches!(g.peek_mut_prehashed(h64, k), Some(e) if e.expires <= now);
        if due {
            let (value, mut retired) = g.remove_prehashed(h64, k);
            // 值（含用户 V）一并进退休批 ⇒ 解锁后才析构（issue#71）。
            retired.value = value;
            expired.fetch_add(1, Ordering::Relaxed);

            return (true, retired);
        }
        (false, Retired::empty())
    }
}

/// 锁边界探针（issue#82/#83/#251）：钉住「哪类用户 trait 在共享 cache 的内部
/// mutex 下/外执行」——**实现边界的回归测试**，不是「mutex 必须永远是实现方式」
/// 的公共承诺。#251 起 `Hash` 已移出锁（探针断言 `Acquired`），`Eq` 与
/// `V::clone` 仍在锁内（探针断言 `WouldBlock`）；将来任一类边界再移动，本组
/// 测试会失败（届时应同步复核契约与文档）。
///
/// 手法（维护者拍板形态，确定性、无 sleep、无子进程）：探针态用
/// `Weak<SyncLruCache<..>>`/`Weak<SyncTtlCache<..>>` 持目标 cache，用户 trait
/// （`Hash`/`Eq`/`Clone`）内升级 Weak 并对**同一个内部 mutex** 调 `try_lock` ⇒
/// 期望 `Err(TryLockError::WouldBlock)`（同线程重入，非重入锁立即失败，不阻塞
/// ⇒ 不会挂死测试进程）。`Poisoned`/`Ok` 都不算「锁被持有」的证据。
///
/// 末段是本组的**反面**用例（issue#203）：遥测事件必须在解锁、退休析构之后才发
/// ⇒ 订阅者里的同一 `try_lock` 必须恒 `Ok`（违规计数 0），另附退休析构序、
/// 重入、panic 边界三条。
#[cfg(test)]
mod lock_boundary_probe {
    use super::{Hash, LruCache, SyncLruCache, SyncTtlCache, TtlCache};
    use std::cell::RefCell;
    use std::hash::Hasher;
    use std::sync::{Arc, TryLockError, Weak};

    /// 探针结论：`try_lock` 的三种结果里**只有 `WouldBlock` 是「临界区确被持有」
    /// 的证据**（`Acquired` = 用户代码在锁外，`Poisoned` = 锁已投毒、均非证据）。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ProbeOutcome {
        Acquired,
        WouldBlock,
        Poisoned,
    }

    thread_local! {
        /// 共享探针态：装入的闭包对目标 cache 的内部 mutex 做 `try_lock`。
        static PROBE: RefCell<Option<Box<dyn Fn() -> ProbeOutcome>>> =
            const { RefCell::new(None) };
        /// 本次操作期间所有探针命中记录（顺序无关 ⇒ 严判：必须**全部**是
        /// `WouldBlock` 且**至少一次**）。
        static PROBE_HITS: RefCell<Vec<ProbeOutcome>> = const { RefCell::new(Vec::new()) };
    }

    /// 装入探针（操作前调用）；`None` = 探针关闭 ⇒ 用户 trait 不记录任何东西。
    fn install_probe(f: Box<dyn Fn() -> ProbeOutcome>) {
        PROBE.with(|p| *p.borrow_mut() = Some(f));
        PROBE_HITS.with(|h| h.borrow_mut().clear());
    }

    /// 卸下探针（操作后调用，防止后续调用污染本次结论）。
    fn uninstall_probe() {
        PROBE.with(|p| *p.borrow_mut() = None);
    }

    /// 用户 trait（`Hash`/`Eq`/`Clone`）内部调用：探针开启时记录 `try_lock` 结果。
    fn probe_hit() {
        let outcome = PROBE.with(|p| {
            let borrowed = p.borrow();
            borrowed.as_ref().map(|f| f())
        });
        if let Some(outcome) = outcome {
            PROBE_HITS.with(|h| h.borrow_mut().push(outcome));
        }
    }

    /// 断言：本次操作期间用户 trait **至少被调用一次**，且每次都观测到内部
    /// mutex 被持有（`try_lock` = `WouldBlock`）。
    fn assert_ran_under_core_mutex(what: &str) {
        let hits = PROBE_HITS.with(|h| h.borrow_mut().drain(..).collect::<Vec<_>>());
        assert!(
            !hits.is_empty(),
            "{what}: 探针未被触发（该用户 trait 未在本次操作中被调用）"
        );
        assert!(
            hits.iter().all(|h| *h == ProbeOutcome::WouldBlock),
            "{what}: 期望用户 trait 在内部 mutex 下执行（try_lock = WouldBlock），实际 = {hits:?}"
        );
    }

    /// 断言（#251 反向面）：本次操作期间用户 trait **至少被调用一次**，且每次
    /// 都在内部 mutex **之外**执行（`try_lock` = `Acquired`）——键 `Hash` 已
    /// 移出临界区的回归锚。
    fn assert_ran_outside_core_mutex(what: &str) {
        let hits = PROBE_HITS.with(|h| h.borrow_mut().drain(..).collect::<Vec<_>>());
        assert!(
            !hits.is_empty(),
            "{what}: 探针未被触发（该用户 trait 未在本次操作中被调用）"
        );
        assert!(
            hits.iter().all(|h| *h == ProbeOutcome::Acquired),
            "{what}: 期望用户 trait 在内部 mutex 外执行（try_lock = Acquired），实际 = {hits:?}"
        );
    }

    /// `SyncLruCache` 探针：对内部 `core` mutex 调 `try_lock`。
    fn lru_probe<K: 'static, V: 'static>(
        cache: &Arc<SyncLruCache<K, V>>,
    ) -> Box<dyn Fn() -> ProbeOutcome> {
        let weak: Weak<SyncLruCache<K, V>> = Arc::downgrade(cache);
        Box::new(move || match weak.upgrade() {
            Some(c) => match c.core.try_lock() {
                Ok(_) => ProbeOutcome::Acquired,
                Err(TryLockError::WouldBlock) => ProbeOutcome::WouldBlock,
                Err(TryLockError::Poisoned(_)) => ProbeOutcome::Poisoned,
            },
            None => ProbeOutcome::Poisoned,
        })
    }

    /// `SyncTtlCache` 探针：对内部 `core` mutex 调 `try_lock`。
    fn ttl_probe<K: 'static, V: 'static>(
        cache: &Arc<SyncTtlCache<K, V>>,
    ) -> Box<dyn Fn() -> ProbeOutcome> {
        let weak: Weak<SyncTtlCache<K, V>> = Arc::downgrade(cache);
        Box::new(move || match weak.upgrade() {
            Some(c) => match c.core.try_lock() {
                Ok(_) => ProbeOutcome::Acquired,
                Err(TryLockError::WouldBlock) => ProbeOutcome::WouldBlock,
                Err(TryLockError::Poisoned(_)) => ProbeOutcome::Poisoned,
            },
            None => ProbeOutcome::Poisoned,
        })
    }

    /// 查表面探针键：`Hash` 记录探针命中（`Eq` 保持普通语义）。
    #[derive(Clone, Debug)]
    struct HashProbeKey(u32);

    impl Hash for HashProbeKey {
        fn hash<H: Hasher>(&self, state: &mut H) {
            probe_hit();
            self.0.hash(state);
        }
    }

    impl PartialEq for HashProbeKey {
        fn eq(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    }

    impl Eq for HashProbeKey {}

    /// 相等面探针键：`Eq` 记录探针命中（`Hash` 保持普通语义）。
    #[derive(Clone, Debug)]
    struct EqProbeKey(u32);

    impl Hash for EqProbeKey {
        fn hash<H: Hasher>(&self, state: &mut H) {
            self.0.hash(state);
        }
    }

    impl PartialEq for EqProbeKey {
        fn eq(&self, other: &Self) -> bool {
            probe_hit();
            self.0 == other.0
        }
    }

    impl Eq for EqProbeKey {}

    /// 借用查询面探针键（`Q` 侧）：`Hash`/`Eq` 均记录命中。
    #[derive(Clone, Debug)]
    struct BorrowProbeKey(u32);

    impl Hash for BorrowProbeKey {
        fn hash<H: Hasher>(&self, state: &mut H) {
            probe_hit();
            self.0.hash(state);
        }
    }

    impl PartialEq for BorrowProbeKey {
        fn eq(&self, other: &Self) -> bool {
            probe_hit();
            self.0 == other.0
        }
    }

    impl Eq for BorrowProbeKey {}

    /// 借用查询面的拥有侧键（`K` 侧）：`Borrow<BorrowProbeKey>`；其 `Hash` 必须与
    /// `Q` 侧一致（`Borrow` 契约：`hash(borrowed) == hash(owner)`），故**不**带探针
    /// ——命中只可能来自调用方的 `Q` 实现。
    #[derive(Clone, Debug)]
    struct OwnedBorrowKey {
        inner: BorrowProbeKey,
    }

    impl std::borrow::Borrow<BorrowProbeKey> for OwnedBorrowKey {
        fn borrow(&self) -> &BorrowProbeKey {
            &self.inner
        }
    }

    impl Hash for OwnedBorrowKey {
        fn hash<H: Hasher>(&self, state: &mut H) {
            // 与 `BorrowProbeKey::hash` 逐字同源（`Borrow` 契约：两者 hash 相等）
            // ——但**不带探针**：命中只可能来自调用方的 `Q` 实现。
            self.inner.0.hash(state);
        }
    }

    impl PartialEq for OwnedBorrowKey {
        fn eq(&self, other: &Self) -> bool {
            self.inner.0 == other.inner.0
        }
    }

    impl Eq for OwnedBorrowKey {}

    /// 读路径探针值（`V` 侧）：`Clone` 记录命中。
    #[derive(Debug)]
    struct CloneProbeValue(u32);

    impl Clone for CloneProbeValue {
        fn clone(&self) -> Self {
            probe_hit();
            Self(self.0)
        }
    }

    /// #251：共享面查表路径（`get`）——键的 `Hash` 在**取锁前**执行（预哈希
    /// 索引；旧契约「Hash 在锁内」随 #251 反转）。
    #[test]
    fn lru_get_hashes_key_outside_core_mutex() {
        let cache = Arc::new(SyncLruCache::<HashProbeKey, u32>::new(8));
        cache.insert(HashProbeKey(1), 1); // 播种阶段探针未装 ⇒ 无命中记录
        install_probe(lru_probe(&cache));
        let got = cache.get(&HashProbeKey(1));
        uninstall_probe();

        assert_eq!(got, Some(1));
        assert_ran_outside_core_mutex("SyncLruCache::get 的键 Hash");
    }

    /// #251：共享面查表路径（`peek`）——键的 `Hash` 在取锁前执行。
    #[test]
    fn lru_peek_hashes_key_outside_core_mutex() {
        let cache = Arc::new(SyncLruCache::<HashProbeKey, u32>::new(8));
        cache.insert(HashProbeKey(1), 1);
        install_probe(lru_probe(&cache));
        let got = cache.peek(&HashProbeKey(1));
        uninstall_probe();

        assert_eq!(got, Some(1));
        assert_ran_outside_core_mutex("SyncLruCache::peek 的键 Hash");
    }

    /// #251：共享面存在性判定（`contains`）——键的 `Hash` 在取锁前执行。
    #[test]
    fn lru_contains_hashes_key_outside_core_mutex() {
        let cache = Arc::new(SyncLruCache::<HashProbeKey, u32>::new(8));
        cache.insert(HashProbeKey(1), 1);
        install_probe(lru_probe(&cache));
        let has = cache.contains(&HashProbeKey(1));
        uninstall_probe();

        assert!(has);
        assert_ran_outside_core_mutex("SyncLruCache::contains 的键 Hash");
    }

    /// #82：共享面相等判定——键的 `Eq` 在内部 mutex 下执行（查表命中即比较）。
    #[test]
    fn lru_get_compares_key_under_core_mutex() {
        let cache = Arc::new(SyncLruCache::<EqProbeKey, u32>::new(8));
        cache.insert(EqProbeKey(1), 1);
        install_probe(lru_probe(&cache));
        let got = cache.get(&EqProbeKey(1));
        uninstall_probe();

        assert_eq!(got, Some(1));
        assert_ran_under_core_mutex("SyncLruCache::get 的键 Eq");
    }

    /// #251：共享面变更路径（`insert` 新键 + `remove`）——键的 `Hash` 在取锁
    /// 前执行；`remove` 消费槽存指纹（探针零命中，由 insert 臂覆盖「至少一次」）。
    #[test]
    fn lru_mutation_hashes_key_outside_core_mutex() {
        let cache = Arc::new(SyncLruCache::<HashProbeKey, u32>::new(8));
        install_probe(lru_probe(&cache));
        cache.insert(HashProbeKey(1), 1);
        cache.insert(HashProbeKey(2), 2);
        let removed = cache.remove(&HashProbeKey(1));
        uninstall_probe();

        assert_eq!(removed, Some(1));
        assert_ran_outside_core_mutex("SyncLruCache::insert/remove 的键 Hash");
    }

    /// #251：TTL 共享面查表路径（`get`）——键的 `Hash` 在**取锁前**执行
    /// （过期检查消费同一指纹）。
    #[test]
    fn ttl_get_hashes_key_outside_core_mutex() {
        let clock = Arc::new(skeleton::clock::MockClock::new());
        let cache = Arc::new(SyncTtlCache::<HashProbeKey, u32>::new(clock, 8));
        cache.insert(HashProbeKey(1), 1, std::time::Duration::from_secs(60));
        install_probe(ttl_probe(&cache));
        let got = cache.get(&HashProbeKey(1));
        uninstall_probe();

        assert_eq!(got, Some(1));
        assert_ran_outside_core_mutex("SyncTtlCache::get 的键 Hash");
    }

    /// #82+#251：借用查询面（`K: Borrow<Q>`）——调用方的 `Q::Hash` 在取锁前
    /// 执行（`Acquired`），`Q::Eq` 仍在内部 mutex 下执行（`WouldBlock`）；一次
    /// `get` 内两者都发生 ⇒ 混合结论按「两类都出现且无第三态」判定。
    #[test]
    fn ttl_borrowed_lookup_hash_outside_eq_under_core_mutex() {
        let clock = Arc::new(skeleton::clock::MockClock::new());
        let cache = Arc::new(SyncTtlCache::<OwnedBorrowKey, u32>::new(clock, 8));
        cache.insert(
            OwnedBorrowKey {
                inner: BorrowProbeKey(1),
            },
            1,
            std::time::Duration::from_secs(60),
        );
        install_probe(ttl_probe(&cache));
        let got = cache.get(&BorrowProbeKey(1));
        uninstall_probe();

        assert_eq!(got, Some(1));
        let hits = PROBE_HITS.with(|h| h.borrow_mut().drain(..).collect::<Vec<_>>());
        assert!(
            hits.contains(&ProbeOutcome::Acquired) && hits.contains(&ProbeOutcome::WouldBlock),
            "借用查询面：Q::Hash 须在锁外（Acquired）、Q::Eq 须在锁内（WouldBlock），实际 = {hits:?}"
        );
        assert!(
            hits.iter()
                .all(|h| matches!(h, ProbeOutcome::Acquired | ProbeOutcome::WouldBlock)),
            "探针出现 Poisoned = 锁被投毒（异常）：{hits:?}"
        );
    }

    /// #83：`SyncLruCache` 读路径——`V::clone` 在内部 mutex 下执行（`get`/`peek`）。
    #[test]
    fn lru_read_clones_value_under_core_mutex() {
        let cache = Arc::new(SyncLruCache::<u32, CloneProbeValue>::new(8));
        cache.insert(1, CloneProbeValue(7));
        install_probe(lru_probe(&cache));
        let got = cache.get(&1);
        let peeked = cache.peek(&1);
        uninstall_probe();

        assert_eq!(got.map(|v| v.0), Some(7));
        assert_eq!(peeked.map(|v| v.0), Some(7));
        assert_ran_under_core_mutex("SyncLruCache::get/peek 的 V::clone");
    }

    /// #83：`SyncTtlCache` 读路径——过期检查与 LRU touch 之后的 `V::clone` 在内部
    /// mutex 下执行（`get`/`peek`）。
    #[test]
    fn ttl_read_clones_value_under_core_mutex() {
        let clock = Arc::new(skeleton::clock::MockClock::new());
        let cache = Arc::new(SyncTtlCache::<u32, CloneProbeValue>::new(clock, 8));
        cache.insert(1, CloneProbeValue(7), std::time::Duration::from_secs(60));
        install_probe(ttl_probe(&cache));
        let got = cache.get(&1);
        let peeked = cache.peek(&1);
        uninstall_probe();

        assert_eq!(got.map(|v| v.0), Some(7));
        assert_eq!(peeked.map(|v| v.0), Some(7));
        assert_ran_under_core_mutex("SyncTtlCache::get/peek 的 V::clone");
    }

    /// 单线程面**没有**共享 mutex ⇒ 用户 trait 在调用方栈上同步执行（不在任何
    /// 临界区内）。本测试只锁定「单线程面无内部锁」这一事实：共享面的
    /// `try_lock` 结论不适用于单线程面（那里不存在可争用的内部 mutex）。
    #[test]
    fn single_threaded_faces_have_no_shared_mutex() {
        let mut lru: LruCache<HashProbeKey, u32> = LruCache::new(8);
        lru.insert(HashProbeKey(1), 1);
        assert_eq!(lru.get(&HashProbeKey(1)), Some(&1));

        let clock = Arc::new(skeleton::clock::MockClock::new());
        let mut ttl: TtlCache<HashProbeKey, u32> = TtlCache::new(clock, 8);
        ttl.insert(HashProbeKey(1), 1, std::time::Duration::from_secs(60));
        assert_eq!(ttl.get(&HashProbeKey(1)), Some(&1));
    }

    #[cfg(feature = "log-embed")]
    struct CallbackSubscriber(Box<dyn Fn() + Send + Sync>);

    #[cfg(feature = "log-embed")]
    impl tracing::Subscriber for CallbackSubscriber {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }

        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }

        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

        fn event(&self, _: &tracing::Event<'_>) {
            (self.0)();
        }

        fn enter(&self, _: &tracing::span::Id) {}

        fn exit(&self, _: &tracing::span::Id) {}
    }

    #[cfg(feature = "log-embed")]
    #[test]
    fn sync_lru_eviction_subscriber_runs_after_core_unlock() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tracing::subscriber::with_default;

        let cache = Arc::new(SyncLruCache::new(1));
        cache.insert("a".to_owned(), 1);
        let violations = Arc::new(AtomicUsize::new(0));
        let observed_cache = Arc::clone(&cache);
        let observed_violations = Arc::clone(&violations);
        let subscriber = CallbackSubscriber(Box::new(move || {
            match observed_cache.core.try_lock() {
                Ok(guard) => drop(guard),
                Err(TryLockError::WouldBlock) => {
                    observed_violations.fetch_add(1, Ordering::SeqCst);
                    return;
                }
                Err(TryLockError::Poisoned(_)) => {
                    observed_violations.fetch_add(1, Ordering::SeqCst);
                    return;
                }
            }
            let _ = observed_cache.len();
        }));

        with_default(subscriber, || cache.insert("b".to_owned(), 2));
        assert_eq!(
            violations.load(Ordering::SeqCst),
            0,
            "host subscriber must run after SyncLruCache releases its mutex"
        );
    }

    #[cfg(feature = "log-embed")]
    #[test]
    fn shared_cache_remains_usable_after_subscriber_panic() {
        use skeleton::clock::MockClock;
        use std::time::Duration;
        use tracing::subscriber::with_default;

        let panics_before = crate::embedded_event_panic_count();
        let lru = SyncLruCache::new(1);
        lru.insert("a".to_owned(), 1);
        with_default(
            CallbackSubscriber(Box::new(|| panic!("injected cache subscriber panic"))),
            || lru.insert("b".to_owned(), 2),
        );
        assert_eq!(
            lru.get(&"b".to_owned()),
            Some(2),
            "LRU mutation survives telemetry panic"
        );

        let clock = Arc::new(MockClock::new());
        let ttl = SyncTtlCache::new(clock.clone(), 1);
        ttl.insert("a".to_owned(), 1, Duration::from_secs(1));
        with_default(
            CallbackSubscriber(Box::new(|| panic!("injected cache subscriber panic"))),
            || ttl.insert("b".to_owned(), 2, Duration::from_secs(1)),
        );
        assert_eq!(
            ttl.get(&"b".to_owned()),
            Some(2),
            "TTL cache remains usable"
        );
        assert!(
            crate::embedded_event_panic_count() > panics_before,
            "订阅者 panic 必须真被引发并被 panic 边界接住（否则本条是空断言）"
        );
    }

    #[cfg(feature = "log-embed")]
    #[test]
    fn sync_ttl_events_run_after_core_unlock() {
        use skeleton::clock::MockClock;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;
        use tracing::subscriber::with_default;

        let clock = Arc::new(MockClock::new());
        let cache = Arc::new(SyncTtlCache::new(clock.clone(), 1));
        let violations = Arc::new(AtomicUsize::new(0));
        let observed_cache = Arc::clone(&cache);
        let observed_violations = Arc::clone(&violations);
        let subscriber = CallbackSubscriber(Box::new(move || {
            match observed_cache.core.try_lock() {
                Ok(guard) => drop(guard),
                Err(TryLockError::WouldBlock) => {
                    observed_violations.fetch_add(1, Ordering::SeqCst);
                    return;
                }
                Err(TryLockError::Poisoned(_)) => {
                    observed_violations.fetch_add(1, Ordering::SeqCst);
                    return;
                }
            }
            let _ = observed_cache.len();
        }));

        with_default(subscriber, || {
            cache.insert("a".to_owned(), 1, Duration::from_secs(1));
            clock.advance(Duration::from_secs(1));
            assert_eq!(cache.get(&"a".to_owned()), None); // lazy TTL event

            cache.insert("b".to_owned(), 2, Duration::from_secs(1));
            clock.advance(Duration::from_secs(1));
            cache.insert("c".to_owned(), 3, Duration::from_secs(1)); // TTL sweep event
            cache.insert("d".to_owned(), 4, Duration::from_secs(1)); // capacity event
            clock.advance(Duration::from_secs(1));
            assert_eq!(cache.purge_expired(), 1); // explicit purge event

            cache.insert("e".to_owned(), 5, Duration::from_secs(1));
            clock.advance(Duration::from_secs(1));
            assert_eq!(cache.peek(&"e".to_owned()), None); // lazy TTL event (peek site)
        });

        assert_eq!(
            violations.load(Ordering::SeqCst),
            0,
            "all SyncTtlCache subscribers must run after the core mutex is released"
        );
    }

    /// 被逐值的析构必须早于事件（issue#203：解锁 → 退休析构 → 再发）。
    /// 变异=把 emit 提到 `retired.retire()` 之前 ⇒ 订阅者读到标志仍为 false ⇒ 红。
    #[cfg(feature = "log-embed")]
    #[test]
    fn sync_lru_eviction_telemetry_runs_after_retired_value_drop() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use tracing::subscriber::with_default;

        struct DropFlag(Arc<AtomicBool>);
        impl Drop for DropFlag {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }

        let dropped = Arc::new(AtomicBool::new(false));
        let cache = SyncLruCache::new(1);
        cache.insert("a".to_owned(), DropFlag(Arc::clone(&dropped)));
        let saw_drop_first = Arc::new(AtomicBool::new(false));
        let observed_dropped = Arc::clone(&dropped);
        let observed_flag = Arc::clone(&saw_drop_first);
        with_default(
            CallbackSubscriber(Box::new(move || {
                observed_flag.store(observed_dropped.load(Ordering::SeqCst), Ordering::SeqCst);
            })),
            || cache.insert("b".to_owned(), DropFlag(Arc::new(AtomicBool::new(false)))),
        );
        assert!(
            saw_drop_first.load(Ordering::SeqCst),
            "容量淘汰事件必须在被逐值析构之后发出（先退休、后发）"
        );
    }

    /// 重入订阅者：回调里再 `insert`（覆盖路径 ⇒ 不产生新事件、无递归）+ `get`
    /// 同一缓存。发点在锁内 ⇒ 非重入 mutex 自锁死 ⇒ 卡到 OS 时钟截止才红。
    #[cfg(feature = "log-embed")]
    #[test]
    fn reentrant_subscriber_can_use_same_cache() {
        use std::sync::mpsc;
        use std::time::Duration as StdDuration;
        use tracing::subscriber::with_default;

        let (done, wait) = mpsc::channel();
        std::thread::spawn(move || {
            let cache = Arc::new(SyncLruCache::new(1));
            cache.insert("a".to_owned(), 1);
            let observed = Arc::clone(&cache);
            let subscriber = CallbackSubscriber(Box::new(move || {
                observed.insert("b".to_owned(), 9); // 覆盖已提交的键：零事件
                let _ = observed.get(&"b".to_owned());
            }));
            with_default(subscriber, || cache.insert("b".to_owned(), 2));
            assert_eq!(
                cache.get(&"b".to_owned()),
                Some(9),
                "回调里的覆盖插入必须生效"
            );
            let _ = done.send(());
        });
        wait.recv_timeout(StdDuration::from_secs(10))
            .expect("订阅者在缓存锁内重入同一缓存 ⇒ 自锁死（issue#203 回归）");
    }

    /// 单线程面：panic 订阅者不得让一次插入停在半途（新键已提交、旧键已逐）。
    /// 本条锁的是「订阅者 panic 已被 `embed_event!` 的 panic 边界吸收」这一行为
    /// 契约（`lib.rs::emit_embedded_event`）——**不是**发点位置的变异探针：
    /// 边界在，事件即使退回到插入中途也不会被打断（实测该变异下本条仍绿）。
    #[cfg(feature = "log-embed")]
    #[test]
    fn single_threaded_ttl_insert_survives_telemetry_panic() {
        use skeleton::clock::MockClock;
        use std::time::Duration;
        use tracing::subscriber::with_default;

        let clock = Arc::new(MockClock::new());
        let mut cache: TtlCache<String, u32> = TtlCache::new(clock, 1);
        cache.insert("a".to_owned(), 1, Duration::from_secs(60));
        with_default(
            CallbackSubscriber(Box::new(|| panic!("injected cache subscriber panic"))),
            || cache.insert("b".to_owned(), 2, Duration::from_secs(60)),
        );
        assert_eq!(cache.get(&"b".to_owned()), Some(&2), "新键必须已提交");
        assert_eq!(cache.get(&"a".to_owned()), None, "满插已逐旧键");
        assert_eq!(cache.len(), 1);
    }

    /// 单线程 `TtlCache` 的「先退休、后发」：被逐值的析构必须早于容量事件。
    /// 变异=把 emit 提到 `retired.retire()` 之前 ⇒ 订阅者读到标志仍为 false ⇒ 红。
    #[cfg(feature = "log-embed")]
    #[test]
    fn single_threaded_ttl_capacity_telemetry_runs_after_retired_value_drop() {
        use skeleton::clock::MockClock;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Duration;
        use tracing::subscriber::with_default;

        struct DropFlag(Arc<AtomicBool>);
        impl Drop for DropFlag {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }

        let dropped = Arc::new(AtomicBool::new(false));
        let clock = Arc::new(MockClock::new());
        let mut cache: TtlCache<String, DropFlag> = TtlCache::new(clock, 1);
        cache.insert(
            "a".to_owned(),
            DropFlag(Arc::clone(&dropped)),
            Duration::from_secs(60),
        );
        let saw_drop_first = Arc::new(AtomicBool::new(false));
        let observed_dropped = Arc::clone(&dropped);
        let observed_flag = Arc::clone(&saw_drop_first);
        with_default(
            CallbackSubscriber(Box::new(move || {
                observed_flag.store(observed_dropped.load(Ordering::SeqCst), Ordering::SeqCst);
            })),
            || {
                cache.insert(
                    "b".to_owned(),
                    DropFlag(Arc::new(AtomicBool::new(false))),
                    Duration::from_secs(60),
                );
            },
        );
        assert!(
            saw_drop_first.load(Ordering::SeqCst),
            "容量淘汰事件必须在被逐值析构之后发出（先退休、后发）"
        );
    }
}

/// 锁外 Clock 边界（issue#101）：注入时钟的 `now_instant` **不得**在 cache mutex
/// 下执行。与 `lock_boundary_probe`（#82/#83：证明键 trait 与读侧 `V::clone`
/// **确实**在锁内）互为反面——本组只钉死「Clock 不在锁内」。
#[cfg(test)]
mod clock_outside_lock {
    use super::SyncTtlCache;
    use skeleton::clock::Clock;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex, TryLockError, Weak};
    use std::time::{Duration, Instant, SystemTime};

    /// 探针读数：`calls` = `now_instant` 调用次数；`under_lock` = 观察到 cache
    /// mutex **已被持有**的次数（必须恒 0——那就是「Clock 在锁内」的回归信号）。
    struct Probe {
        calls: AtomicU64,
        under_lock: AtomicU64,
    }

    impl Probe {
        fn new() -> Self {
            Self {
                calls: AtomicU64::new(0),
                under_lock: AtomicU64::new(0),
            }
        }

        /// 对目标缓存的内部 mutex 做 `try_lock`：`WouldBlock` = 本次 Clock 调用
        /// 就发生在临界区里（同线程重入，非重入锁立即失败 ⇒ 不阻塞、不挂死）。
        fn hit(&self, target: &Mutex<Weak<SyncTtlCache<u32, u32>>>) {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let weak = target.lock().expect("probe 目标缓存锁").clone();
            if let Some(cache) = weak.upgrade() {
                match cache.core.try_lock() {
                    Ok(_) | Err(TryLockError::Poisoned(_)) => {}
                    Err(TryLockError::WouldBlock) => {
                        self.under_lock.fetch_add(1, Ordering::SeqCst);
                    }
                }
            }
        }
    }

    /// 探针钟：每次 `now_instant` 观测 cache mutex 是否被持有（时间恒为 `base`）。
    struct ProbeClock {
        base: Instant,
        target: Mutex<Weak<SyncTtlCache<u32, u32>>>,
        probe: Probe,
    }

    impl Clock for ProbeClock {
        fn now_instant(&self) -> Instant {
            self.probe.hit(&self.target);
            self.base
        }

        fn now_system(&self) -> SystemTime {
            SystemTime::UNIX_EPOCH
        }
    }

    fn probe_cache(cap: usize) -> (Arc<ProbeClock>, Arc<SyncTtlCache<u32, u32>>) {
        let clock = Arc::new(ProbeClock {
            base: Instant::now(),
            target: Mutex::new(Weak::new()),
            probe: Probe::new(),
        });
        let cache = Arc::new(SyncTtlCache::new(Arc::clone(&clock) as Arc<dyn Clock>, cap));
        *clock.target.lock().expect("probe 目标缓存锁") = Arc::downgrade(&cache);
        (clock, cache)
    }

    /// #101：满插路径（过期清扫 + 容量淘汰都走到）的每次 Clock 调用都在 cache
    /// mutex 之外——两阶段共多次取样，但**一次都不在锁内**。
    #[test]
    fn insert_reads_clock_outside_cache_mutex() {
        let (clock, cache) = probe_cache(2);
        cache.insert(1, 1, Duration::from_secs(60));
        cache.insert(2, 2, Duration::from_secs(60));
        cache.insert(3, 3, Duration::from_secs(60)); // 满插：清扫 + 逐 LRU 尾
        assert_eq!(cache.len(), 2);

        let calls = clock.probe.calls.load(Ordering::SeqCst);
        assert!(calls >= 4, "insert 两阶段都读到时钟（实际 {calls} 次）");
        assert_eq!(
            clock.probe.under_lock.load(Ordering::SeqCst),
            0,
            "insert 的 Clock 调用必须在 cache mutex 之外"
        );
    }

    /// 探针鉴别力对照：**故意**在临界区内取样 ⇒ 探针必须记到 `WouldBlock`。
    /// （证明上面那个「0 次」不是探针失效的空断言。）
    #[test]
    fn probe_detects_clock_read_inside_cache_mutex() {
        let (clock, cache) = probe_cache(2);
        let g = cache.lock_core();
        let _ = clock.now_instant();
        drop(g);

        assert_eq!(clock.probe.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            clock.probe.under_lock.load(Ordering::SeqCst),
            1,
            "对照：锁内取样必须被探针抓到（否则上面的 0 次无意义）"
        );
    }

    /// 可重入钟：`now_instant` 内调同一缓存的 `len`/`contains`——满插路径不得
    /// 自锁。先 `try_lock` 判定锁可用：若实现把 Clock 读回锁内，这里在阻塞前
    /// 就确定性失败（而非挂死测试进程）。
    struct ReentrantClock {
        base: Instant,
        target: Mutex<Weak<SyncTtlCache<u32, u32>>>,
        nested: AtomicBool,
    }

    impl Clock for ReentrantClock {
        fn now_instant(&self) -> Instant {
            if self.nested.swap(true, Ordering::SeqCst) {
                // 内层（由 `contains`/`get` 自己的时钟读触发）：不再递归探测。
                return self.base;
            }
            let weak = self.target.lock().expect("probe 目标缓存锁").clone();
            if let Some(cache) = weak.upgrade() {
                if let Err(TryLockError::WouldBlock) = cache.core.try_lock() {
                    panic!("Clock 在 cache mutex 内执行（issue#101 回归：重入自锁面）");
                }
                let _ = cache.len();
                let _ = cache.contains(&1);
            }
            self.nested.store(false, Ordering::SeqCst);
            self.base
        }

        fn now_system(&self) -> SystemTime {
            SystemTime::UNIX_EPOCH
        }
    }

    #[test]
    fn reentrant_clock_can_read_same_cache() {
        let clock = Arc::new(ReentrantClock {
            base: Instant::now(),
            target: Mutex::new(Weak::new()),
            nested: AtomicBool::new(false),
        });
        let cache = Arc::new(SyncTtlCache::new(Arc::clone(&clock) as Arc<dyn Clock>, 2));
        *clock.target.lock().expect("probe 目标缓存锁") = Arc::downgrade(&cache);

        cache.insert(1, 1, Duration::from_secs(60));
        cache.insert(2, 2, Duration::from_secs(60));
        cache.insert(3, 3, Duration::from_secs(60)); // 满插：清扫 + 驱逐
        assert_eq!(cache.get(&3), Some(3));
    }

    /// panic 钟：在第 **2** 次读取（阶段 2 的清扫时间快照）展开——锁外 ⇒ 不投毒
    /// （本类型 poison 策略是 fail-fast，炮在锁内会让后续访问全炸）。
    struct PanicClock {
        base: Instant,
        /// 剩余放行次数：减到 0 的那次读取 panic（0 = 已解除）。
        remaining: AtomicU64,
    }

    impl Clock for PanicClock {
        fn now_instant(&self) -> Instant {
            if self.remaining.load(Ordering::SeqCst) > 0
                && self.remaining.fetch_sub(1, Ordering::SeqCst) == 1
            {
                panic!("clock boom（锁外展开）");
            }
            self.base
        }

        fn now_system(&self) -> SystemTime {
            SystemTime::UNIX_EPOCH
        }
    }

    #[test]
    fn clock_panic_expands_outside_cache_mutex_and_cache_stays_usable() {
        let clock = Arc::new(PanicClock {
            base: Instant::now(),
            remaining: AtomicU64::new(0),
        });
        let cache = SyncTtlCache::<u32, u32>::new(Arc::clone(&clock) as Arc<dyn Clock>, 2);
        cache.insert(1, 1, Duration::from_secs(60));

        // 阶段 1 的读取放行，阶段 2 的清扫快照 panic（旧实现此刻持锁 ⇒ 投毒）。
        clock.remaining.store(2, Ordering::SeqCst);
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            cache.insert(2, 2, Duration::from_secs(60));
        }));
        assert!(caught.is_err(), "clock panic 原样传播给调用方");

        // 锁未被毒：后续读写照常（poison 策略是 fail-fast ⇒ 毒了这里必炸）。
        assert_eq!(cache.get(&1), Some(1));
        cache.insert(3, 3, Duration::from_secs(60));
        assert_eq!(cache.len(), 2);
    }
}
