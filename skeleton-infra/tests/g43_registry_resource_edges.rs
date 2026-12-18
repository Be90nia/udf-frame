#![cfg(feature = "memgov")]
//! G43 BoundedRegistry 资源语义边界钉测（#319：G43-D5）。
//!
//! 覆盖分工（与 `tests/memgov.rs` 不重复）：那边有 Reject 满额（N 容量）、
//! EvictOldest 语义、借用查找/摘除零分配锚、摘除后重插、Clone 深拷贝；本
//! 文件钉 **capacity=1 极端档**与 **evicted 值的析构时机**（公共调用点同步
//! 析构——struct 文档「无内部锁 ⇒ 锁内 Drop 重入面结构性不存在」的行为面）。

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use skeleton_infra::memgov::{BoundError, BoundedRegistry, Eviction};

/// 析构计数 guard：随值活在注册表里，被淘汰/摘除时计数 +1。
struct Tombstone(Arc<AtomicUsize>);

impl Drop for Tombstone {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

/// capacity=1 churn：EvictOldest 逐最旧——每次插入淘汰恰一个旧值，被淘汰值
/// 在 insert 调用点**同步析构**（返回前已计数，无延迟/无批处理）。
#[test]
fn capacity_one_registry_churn_drops_evicted_at_insert_site() {
    let drops = Arc::new(AtomicUsize::new(0));
    let mut reg: BoundedRegistry<u64, Tombstone> = BoundedRegistry::new(1, Eviction::EvictOldest);

    reg.insert(1, Tombstone(Arc::clone(&drops)))
        .expect("空表插入必成");
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    assert_eq!(reg.len(), 1);

    reg.insert(2, Tombstone(Arc::clone(&drops)))
        .expect("淘汰后插入必成");
    assert_eq!(
        drops.load(Ordering::SeqCst),
        1,
        "被淘汰值在 insert 调用点同步析构（公共调用点，无内部锁延迟）"
    );
    assert_eq!(reg.len(), 1, "容量恒 1，禁静默超额");

    reg.insert(3, Tombstone(Arc::clone(&drops)))
        .expect("churn 插入必成");
    assert_eq!(drops.load(Ordering::SeqCst), 2, "逐最旧：淘汰 key=2");
    let keys: Vec<u64> = reg.iter().map(|(k, _)| *k).collect();
    assert_eq!(keys, vec![3], "只余最新键，升序确定序");
    assert_eq!(drops.load(Ordering::SeqCst), 2);
    drop(reg);
    assert_eq!(
        drops.load(Ordering::SeqCst),
        3,
        "表本身析构时回收最后一个存活值"
    );
}

/// capacity=1 + Reject：满额显式 `Err(BoundError)`（fail-closed，内容不动）；
/// `remove` 腾位后同键/新键可重插，Reject 语义不被 remove 改写。
#[test]
fn capacity_one_reject_full_is_fail_closed_and_reinsert_after_remove() {
    let mut reg: BoundedRegistry<&str, u8> = BoundedRegistry::new(1, Eviction::Reject);
    reg.insert("a", 1).expect("空表插入必成");

    let err = reg
        .insert("b", 2)
        .expect_err("满额 Reject 必须显式拒绝（禁静默超额）");
    assert_eq!(err, BoundError { capacity: 1 });
    assert_eq!(reg.get("b"), None, "被拒任务不入表");
    assert_eq!(reg.get("a"), Some(&1), "原内容不动");
    assert_eq!(reg.len(), 1);

    assert_eq!(reg.remove("a"), Some(1), "摘除返回值");
    assert!(reg.is_empty());
    reg.insert("b", 2).expect("remove 腾位后重插必成");
    reg.insert("a", 3)
        .expect_err("重插后再度满额：Reject 语义不回归");
    assert_eq!(reg.get("b"), Some(&2));
    assert_eq!(reg.get("a"), None);
    assert_eq!(reg.len(), 1);
}
