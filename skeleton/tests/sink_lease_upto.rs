//! G07 validation-gap 收口（issue#258）：`SinkLease::upto` 的 skeleton 侧形态测。
//!
//! 审计（docs/audit/phase2/G01-G16-skeleton.md §G07④）：`upto`（部分租借，
//! issue#250 宽度预算）的契约测试此前全在 infra 侧（`compose_branch_budget.rs`），
//! skeleton 侧直测只有 `all` 路径——本文件把 `upto` 的三态契约钉在定义 crate：
//! 借出量 = min(父剩余, cap)、父不限额度时借出 cap（记账空转）、RAII Drop 归还。

use skeleton::{Effect, EffectBuf, Infallible, SinkLease};

type E = Effect<(), Infallible>;

fn emit() -> E {
    Effect::Emit(())
}

fn buf(cap: Option<usize>) -> EffectBuf<(), Infallible> {
    let mut b = EffectBuf::new();
    b.set_staging_cap(cap);
    b
}

/// 借出量 = min(父剩余, cap)：cap 大于剩余时被夹到剩余；持有期间父可写额度
/// 归零，Drop 后全额归还。
#[test]
fn upto_clamps_to_parent_remaining_and_returns_on_drop() {
    let mut root = buf(Some(3));
    root.push(emit()); // 已用 1，剩 2
    assert_eq!(root.remaining_limit(), Some(2));

    let mut lease = SinkLease::upto(&mut root, 5);
    assert_eq!(lease.capacity(), Some(2), "cap=5 > 剩余 2 ⇒ 借出量夹到 2");
    assert_eq!(
        lease.sink().remaining_limit(),
        Some(0),
        "持有期间父额度被借空（经租约读父）"
    );

    drop(lease); // RAII：未显式 release_unused 也全额归还
    assert_eq!(root.remaining_limit(), Some(2), "Drop 归还剩余额度");
    assert!(!root.overflowed());
}

/// 借出量 = min(父剩余, cap)：cap 小于剩余时只借 cap，父保留差额；归还后父
/// 额度回满。
#[test]
fn upto_takes_less_than_remaining_and_keeps_parent_headroom() {
    let mut root = buf(Some(3));
    root.push(emit()); // 剩 2

    let mut lease = SinkLease::upto(&mut root, 1);
    assert_eq!(lease.capacity(), Some(1), "cap=1 < 剩余 2 ⇒ 恰借 1");
    assert_eq!(lease.sink().remaining_limit(), Some(1), "父保留 1 条差额");

    lease.release_unused(0);
    drop(lease);
    assert_eq!(root.remaining_limit(), Some(2));
}

/// 父不限额度（`set_staging_cap(None)`）时 `upto` 借出 `cap`——记账空转：
/// 租约 `capacity` 仍如实报告，父的「不限」语义不受租约借还扰动。
#[test]
fn upto_on_unlimited_parent_borrows_cap_without_accounting() {
    let mut root = buf(None);
    assert_eq!(root.remaining_limit(), None);

    let mut lease = SinkLease::upto(&mut root, 4);
    assert_eq!(lease.capacity(), Some(4), "父不限额度 ⇒ 借出量 = cap");
    assert_eq!(lease.sink().remaining_limit(), None, "记账空转：父语义不变");

    drop(lease);
    assert_eq!(root.remaining_limit(), None);
}
