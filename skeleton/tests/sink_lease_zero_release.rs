//! gh-283 回归钉：`SinkLease::release_one` 零额度（`reserved == Some(0)`）必须 no-op。
//!
//! 修复前 bug：零额度时仍向父 sink 裸返还 1 credit，重复调用凭空超发父额度
//! （预算 1 → 2 → 3…），破坏 ADR-0011「父已暂存 + 子存活 ≤ 预算」硬不变量。
//! 守恒场景：upto(1) 借 1 → release_one ×2 → 父额度仍 = 初始。

use skeleton::{EffectBuf, Infallible, SinkLease};

fn buf(cap: Option<usize>) -> EffectBuf<(), Infallible> {
    let mut b = EffectBuf::new();
    b.set_staging_cap(cap);
    b
}

/// 从未借到额度（upto(0) ⇒ reserved = Some(0)）时，重复 release_one 父额度不变。
#[test]
fn sink_lease_release_one_on_zero_reserved_is_noop() {
    let mut root = buf(Some(2));
    let mut lease = SinkLease::upto(&mut root, 0);
    assert_eq!(lease.capacity(), Some(0), "cap=0 ⇒ 借出 0 条");

    lease.release_one();
    lease.release_one();
    lease.release_one();
    assert_eq!(lease.capacity(), Some(0), "本地 reserved 保持 0");

    drop(lease); // RAII：归还未释放的 0 条
    assert_eq!(
        root.remaining_limit(),
        Some(2),
        "重复零额度 release_one 后父额度仍 = 初始"
    );
    assert!(!root.overflowed());
}

/// 守恒场景（gh-283 示例）：预算 1、upto(1) 借 1 → release_one ×2 → 父额度仍 = 1。
#[test]
fn sink_lease_upto1_release_one_twice_keeps_parent_quota_at_initial() {
    let mut root = buf(Some(1));
    let mut lease = SinkLease::upto(&mut root, 1);
    assert_eq!(lease.capacity(), Some(1));
    assert_eq!(
        lease.sink().remaining_limit(),
        Some(0),
        "持有期父额度被借空"
    );

    lease.release_one(); // 第一次：合法归还借出的 1 条
    assert_eq!(lease.capacity(), Some(0), "本地 reserved 归 0");
    assert_eq!(lease.sink().remaining_limit(), Some(1), "父额度恢复到初始");

    lease.release_one(); // 第二次：零额度必须 no-op
    lease.release_one(); // 第三次：同上
    assert_eq!(lease.capacity(), Some(0));

    drop(lease);
    assert_eq!(
        root.remaining_limit(),
        Some(1),
        "重复 release_one 后父额度仍 = 初始（不超发）"
    );
    assert!(!root.overflowed());
}
