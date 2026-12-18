#![cfg(feature = "pool")]
//! issue#324（G48 §7）：resize / 归还的**确定性交错闸**——在
//! `resize_shrink_racing_returns_never_breaches_new_idle_cap`（3 轮 barrier
//! stress，回归守护）之外补确定性控制路径：
//!
//! - 闸 A：归还先按**旧 cap** 入槽 ⇒ 后续 resize 的逐片裁剪必然覆盖它
//!   （终态 Σidle ≤ 新 cap、字节按入池存储权重回卷）；
//! - 闸 B（留存/拒收两臂）：resize 先**发布新 cap** ⇒ 其后的归还只能按新
//!   cap 裁决——本片份额有余则留存，份额为零则拒收丢弃；
//! - max 轴合法中间态：缩 max 不夺借出，alive 短暂高于新 max（分开断言），
//!   归还按新配额收敛到 Σalive ≤ max。
//!
//! 两条闸把「store → 裁剪」与「发布 → 归还裁决」两种先后序钉死为确定性
//! 单线程次序，不依赖随机 stress；配额一律在片锁内读的收敛论证由此可证。

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use skeleton_infra::objpool::{ByteBudget, ObjectPool, ObjectPoolTuning};

/// 析构可计数探针（拒收丢弃的销毁证据）。
struct Probe {
    drops: Arc<AtomicUsize>,
}

impl Probe {
    fn new(drops: &Arc<AtomicUsize>) -> Self {
        Self {
            drops: Arc::clone(drops),
        }
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::SeqCst);
    }
}

/// 闸 A：旧 cap 下入槽的件被后续 resize 裁剪覆盖（含字节按存储权重回卷、
/// 容量因计数、逐片 ≤ 新份额）。
#[test]
fn return_under_old_cap_is_trimmed_by_subsequent_resize() {
    let budget = Arc::new(ByteBudget::new(1 << 20));
    // max=4 / idle_cap=4 ⇒ 4 片、每片份额 1（share(4,4,i)=1）。
    let pool = ObjectPool::with_shared_byte_quota(
        4,
        4,
        || vec![0u8; 16],
        Arc::clone(&budget),
        |b: &Vec<u8>| b.capacity(),
    );

    let mut handles = Vec::new();
    for _ in 0..4 {
        handles.push(pool.acquire());
    }
    drop(handles); // 归还：每片留存 1 件（旧 cap 份额恰满），held = 4 × 16 = 64。
    assert_eq!(pool.metrics().core.idle, 4);
    assert_eq!(budget.held(), 64);

    // 发布新 cap=2 后逐片裁剪：share(2,4,0)=share(2,4,1)=1，其余 0 ⇒ 裁 2 件。
    pool.resize(ObjectPoolTuning {
        max: 4,
        idle_cap: 2,
    })
    .expect("合法调参");

    let metrics = pool.metrics();
    assert_eq!(metrics.core.idle, 2, "终态 Σidle ≤ 新 idle_cap");
    assert_eq!(metrics.core.dropped_overflow, 2, "裁剪走容量因计数");
    assert_eq!(budget.held(), 32, "被裁件按入池存储权重回卷");

    let quotas = pool.shard_quotas();
    let total_alive: usize = quotas.iter().map(|q| q.alive).sum();
    assert_eq!(total_alive, 2, "Σalive = Σidle（无借出）");
    assert!(
        quotas.iter().all(|q| q.idle <= q.idle_cap_share),
        "逐片 idle ≤ 新份额：{quotas:?}"
    );
}

/// 闸 B·留存臂：resize 先发布新 cap，其后的归还按新 cap 裁决——本片份额
/// 有余则留存。
#[test]
fn return_after_resize_publish_retains_within_new_cap() {
    let pool = ObjectPool::new(4, 4, || vec![0u8; 8]); // 4 片、份额各 1。

    let handle = pool.acquire(); // home = 片 0（首线程首件）。
    pool.resize(ObjectPoolTuning {
        max: 4,
        idle_cap: 1,
    })
    .expect("合法调参");
    // 发布后 share(1,4,0)=1、其余 0。归还按新 cap 裁决：片 0 idle 0 < 1 ⇒ 留存。
    drop(handle);

    let metrics = pool.metrics();
    assert_eq!(metrics.core.idle, 1, "新 cap 下片 0 有 1 份额 ⇒ 留存");
    let quotas = pool.shard_quotas();
    assert_eq!(quotas[0].idle, 1);
    assert_eq!(quotas[0].idle_cap_share, 1);
}

/// 闸 B·拒收臂：新 cap 下本片份额为零 ⇒ 归还按新 cap 拒收，跨片迁移也无处
/// 可去（其余片份额同为 0），对象丢弃 + 容量因计数；终态 Σidle ≤ 新 cap。
#[test]
fn return_after_resize_publish_rejects_when_new_cap_share_is_zero() {
    let drops = Arc::new(AtomicUsize::new(0));
    let pool = {
        let drops = Arc::clone(&drops);
        ObjectPool::new(4, 4, move || Probe::new(&drops))
    };

    let first = pool.acquire(); // home = 片 0。
    let second = pool.acquire(); // 片 0 alive 满 ⇒ 片 1 认领，home = 片 1。
    // 片分布经 shard_quotas 观察（句柄不暴露 home 片——诊断走逐片快照）。
    let occupied = pool
        .shard_quotas()
        .iter()
        .filter(|q| q.borrowed == 1)
        .count();
    assert_eq!(occupied, 2, "两件应各占一片（份额各 1 的宇宙认领）");

    // 发布新 cap=1：share(1,4,0)=1、其余片 0。
    pool.resize(ObjectPoolTuning {
        max: 4,
        idle_cap: 1,
    })
    .expect("合法调参");

    drop(first); // 片 0：idle 0 < 1 ⇒ 留存。
    drop(second); // 片 1 份额 0 ⇒ 迁移（片 2/3 份额 0）全拒 ⇒ 丢弃。

    let metrics = pool.metrics();
    assert_eq!(metrics.core.idle, 1, "只有片 0 的件留存");
    assert_eq!(metrics.core.dropped_overflow, 1, "拒收走容量因计数");
    assert_eq!(drops.load(Ordering::SeqCst), 1, "拒收件已析构");
    let total_alive: usize = pool.shard_quotas().iter().map(|q| q.alive).sum();
    assert!(total_alive <= 1, "终态 Σalive ≤ 新 idle_cap 对应宇宙上界");
}

/// max 轴合法中间态：缩 max 不夺借出——borrowed 短暂高于新 max、水位 > 1.0
/// （中间态如实呈现，分开断言），归还按新配额收敛到 Σalive ≤ max。
#[test]
fn max_shrink_keeps_borrowed_and_converges_on_return() {
    let pool = ObjectPool::new(4, 4, || vec![0u8; 8]); // 4 片、份额各 1。

    let first = pool.acquire(); // 片 0。
    let second = pool.acquire(); // 片 1。
    pool.resize(ObjectPoolTuning {
        max: 1,
        idle_cap: 1,
    })
    .expect("合法调参");

    let metrics = pool.metrics();
    assert_eq!(metrics.core.max, 1, "新 max 已发布");
    assert_eq!(metrics.core.borrowed, 2, "缩容不夺借出");
    assert!(
        metrics.core.watermark > 1.0,
        "借出水位合法地高于 1.0（中间态如实呈现）"
    );

    drop(first); // 片 0：idle 份额 1 有余 ⇒ 留存；片 1 的借出不涉该片。
    drop(second); // 片 1：idle 份额 0 ⇒ 迁移全拒 ⇒ 丢弃 + alive 回卷。

    let metrics = pool.metrics();
    assert_eq!(metrics.core.borrowed, 0, "借出全部收敛");
    let total_alive: usize = pool.shard_quotas().iter().map(|q| q.alive).sum();
    assert!(
        total_alive <= 1,
        "终态 Σalive ≤ 新 max（借出合法中间态收敛）"
    );
    assert_eq!(metrics.core.idle, 1, "Σidle ≤ 新 idle_cap");
}
