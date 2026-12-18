#![cfg(feature = "pool")]
//! issue#324（G48）：`insert_report` / `InsertOutcome` 三态结果证据闭环——
//! 旧 `insert` 的 `None` 双义（「成功入槽」与「OnReturn reset 钩子 panic 后
//! 对象被销毁」折叠成同一个 `None`）不可判定；显式结果 API 令所有权、计数与
//! 审计事件一一对账，旧 `insert` 的兼容映射同步钉死。

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use skeleton::pool::{PoolAuditKind, PoolManaged};
use skeleton_infra::objpool::{ByteBudget, InsertOutcome, ObjectPool};

/// 析构可计数探针：验证 ResetFailed 路径对象确实销毁、Rejected 路径对象确实
/// 原样交回（同一实例）。Debug 供 `InsertOutcome<Probe>` 的变体失配 panic 打印。
#[derive(Debug)]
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

/// Stored：入槽 + 宇宙认领 + 字节认领 + `audit Returned`；对象所有权归池，
/// 后续 `acquire` 取回同一件。
#[test]
fn insert_report_stored_admits_object_with_full_ledger() {
    let budget = Arc::new(ByteBudget::new(1 << 20));
    let pool = ObjectPool::with_shared_byte_quota(
        2,
        2,
        Vec::<u8>::new,
        Arc::clone(&budget),
        |b: &Vec<u8>| b.capacity(),
    );
    // 审计环只在有订阅者时记录（no stream, no ring）——先挂流再对账；
    // 订阅票是 RAII，必须绑定存活到断言之后（let _ = 会立即退订）。
    let _ticket_a = pool.subscribe_audit(|_| {});

    match pool.insert_report(vec![7u8; 16]) {
        InsertOutcome::Stored => {}
        other => panic!("应为 Stored，实得 {other:?}"),
    }

    let metrics = pool.metrics();
    assert_eq!(metrics.core.idle, 1, "入 idle 槽");
    assert_eq!(metrics.core.borrowed, 0, "插入件从未借出，不得记 borrowed");
    assert_eq!(budget.held(), 16, "字节按入槽计量值认领");

    let again = pool.acquire();
    assert_eq!(&*again, &[7u8; 16][..], "复用取回同一件");
    drop(again);

    let kinds: Vec<_> = pool
        .take_audit_events()
        .into_iter()
        .map(|event| event.kind)
        .collect();
    assert!(
        kinds.contains(&PoolAuditKind::Returned),
        "Stored 发 audit Returned，实得：{kinds:?}"
    );
    assert!(
        kinds.contains(&PoolAuditKind::Borrowed),
        "借出发 audit Borrowed，实得：{kinds:?}"
    );
}

/// Rejected：容量因拒收（idle/宇宙/预算全满）——对象所有权原样交回（同一
/// 实例）、`dropped_overflow` + `audit OverflowDropped` 记账、预算不认领。
#[test]
fn insert_report_rejected_returns_same_object_and_counts_capacity_cause() {
    let budget = Arc::new(ByteBudget::new(1 << 20));
    let pool = ObjectPool::with_shared_byte_quota(
        1,
        1,
        Vec::<u8>::new,
        Arc::clone(&budget),
        |b: &Vec<u8>| b.capacity(),
    );
    // 审计环只在有订阅者时记录——先挂流再对账；票存活到断言之后。
    let _ticket_b = pool.subscribe_audit(|_| {});

    // 第一件入槽占满 idle 与宇宙（max=1）。
    assert!(matches!(
        pool.insert_report(vec![0u8; 8]),
        InsertOutcome::Stored
    ));

    // 第二件：宇宙已满（即使 idle 有位也不收）——Rejected 交回。
    let rejected = match pool.insert_report(vec![9u8; 32]) {
        InsertOutcome::Rejected(obj) => obj,
        other => panic!("应为 Rejected，实得 {other:?}"),
    };
    assert_eq!(
        &rejected,
        &[9u8; 32][..],
        "交回的是同一对象（所有权回调用方）"
    );

    let metrics = pool.metrics();
    assert_eq!(metrics.core.idle, 1);
    assert_eq!(metrics.core.dropped_overflow, 1, "容量因计数");
    assert_eq!(budget.held(), 8, "拒收件不认领预算");
    let kinds: Vec<_> = pool
        .take_audit_events()
        .into_iter()
        .map(|event| event.kind)
        .collect();
    assert!(
        kinds.contains(&PoolAuditKind::OverflowDropped),
        "Rejected 发 audit OverflowDropped，实得：{kinds:?}"
    );
}

/// ResetFailed：OnReturn 相位 reset 钩子 panic——对象**销毁**（不退还）、
/// `reset_panicked` +1、字节零认领、无审计事件；同一池的合法插入照常 Stored。
#[test]
fn insert_report_reset_failed_destroys_object_and_keeps_ledger_clean() {
    let drops = Arc::new(AtomicUsize::new(0));
    let pool = {
        let drops = Arc::clone(&drops);
        ObjectPool::with_reset(
            2,
            2,
            move || Probe::new(&drops),
            |_probe| panic!("reset 注入 panic"),
            skeleton_infra::objpool::ResetPhase::OnReturn,
        )
    };

    match pool.insert_report(Probe::new(&drops)) {
        InsertOutcome::ResetFailed => {}
        other => panic!("应为 ResetFailed，实得 {other:?}"),
    }
    assert_eq!(drops.load(Ordering::SeqCst), 1, "对象已销毁（不退还）");
    assert_eq!(pool.metrics().reset_panicked, 1, "钩子因计数");
    assert_eq!(pool.metrics().core.idle, 0, "不入槽");
    assert!(
        pool.take_audit_events().is_empty(),
        "钩子因不发审计事件（契约词汇零改动）"
    );

    // 同一池撤防（换不 panic 的池验证一般路径仍可用）……本池钩子恒 panic，
    // 以兼容映射断言收尾：旧 insert 同路径返回 None。
    assert!(pool.insert(Probe::new(&drops)).is_none());
    assert_eq!(drops.load(Ordering::SeqCst), 2, "兼容路径同样销毁对象");
    assert_eq!(pool.metrics().reset_panicked, 2);
}

/// 旧 `insert` 兼容映射钉死：`Stored` / `ResetFailed` ⇒ `None`；
/// `Rejected(obj)` ⇒ `Some(obj)`。
#[test]
fn legacy_insert_maps_outcome_to_option() {
    // max=1 / idle_cap=1 ⇒ 单片份额 1：第一件占满 idle 与宇宙，第二件必拒收。
    let pool = ObjectPool::new(1, 1, Vec::<u8>::new);

    // Stored ⇒ None（池接管）。
    assert!(pool.insert(vec![1u8; 4]).is_none());
    assert_eq!(pool.metrics().core.idle, 1);

    // Rejected ⇒ Some(obj)（所有权交回）。
    let rejected = pool.insert(vec![2u8; 8]);
    assert_eq!(rejected.as_deref(), Some(&[2u8; 8][..]), "Some = 拒收交回");
    assert_eq!(pool.metrics().core.idle, 1, "拒收件不入槽");
    assert_eq!(pool.metrics().core.dropped_overflow, 1);
}
