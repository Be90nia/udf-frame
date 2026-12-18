#![cfg(feature = "pool")]
//! issue#324（G48）：回调重入防护的**活动池身份栈**证据闭环。
//!
//! 旧实现是「当前池身份」单值槽（仅 debug），两个可复现盲区：
//! ①同池 insert/归还的**锁前递归面**——weight 钩子内同池 `insert` 会在任何
//!   片锁之前再次触发计量，取锁点防呆来不及拦，可递归到栈耗尽；
//! ②间接 A→B→A **身份覆盖**——B 的钩子把单值槽覆盖成 B，仍在执行的外层 A
//!   从检查视野消失，绕过检查。
//!
//! 本文件钉住新语义：同池递归 fail-fast（debug 与 release 同判）、A→B→A
//! fail-fast、A→B 合法、panic unwind 后身份栈恢复、账本与预算回到基线、池在
//! 撤防后仍可用；factory 同例试题（同池 acquire fail-fast 且预留恰好回滚一次 /
//! 跨池合法 / A→B→A fail-fast / 并发不误判）同文件归口。
//!
//! 等待纪律（wave2b 教训）：所有并发段只用 join 收敛（借还路径永不阻塞、
//! 无等待谓词、无轮询、无 sleep），断言全部在 join 之后做——等待余量由
//! join 的确定性收敛保证，不存在「参数给不足」的等待面。

use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};

use skeleton_infra::objpool::{ByteBudget, ObjectPool};

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_default()
}

fn assert_panic_contains<T>(outcome: Result<T, Box<dyn std::any::Any + Send>>, needle: &str) {
    // 不用 expect_err：T（如 Pooled）未必实现 Debug。
    let Err(payload) = outcome else {
        panic!("必须以 panic 暴露（禁静默跳过）");
    };
    let message = panic_message(&*payload);
    assert!(
        message.contains(needle),
        "panic 成因应为「{needle}」，实得：{message}"
    );
}

// ── weight 钩子：同池递归（锁前递归面） ──

/// weight 钩子内调用**同一池**的 `insert`：旧实现在任何片锁之前再次触发计量
/// （无限递归到栈耗尽）；新实现于调用用户钩子前按活动身份栈检出 fail-fast。
/// 撤防后账本/预算回基线、池仍可用（身份栈 unwind 逐层弹出，无脏身份）。
#[test]
fn same_pool_insert_inside_weight_hook_fails_fast_without_recursion() {
    let budget = Arc::new(ByteBudget::new(1 << 20));
    let first_call = AtomicBool::new(true);
    let pool: Arc<ObjectPool<Vec<u8>>> =
        Arc::new_cyclic(|weak: &std::sync::Weak<ObjectPool<Vec<u8>>>| {
            let weak = weak.clone();
            ObjectPool::with_shared_byte_quota(
                2,
                2,
                || vec![0u8; 8],
                Arc::clone(&budget),
                move |b| {
                    // 仅首次触发递归面（之后钩子干净，用于撤防后可用性验证）。
                    if first_call.swap(false, Ordering::SeqCst) {
                        let live = weak.upgrade().expect("钩子运行期池必然存活");
                        // 递归面：insert → push_inserted → weight_of（片锁之前）
                        // 再次进钩子。
                        let _ = live.insert(vec![0u8; 8]);
                    }
                    b.capacity()
                },
            )
        });

    let obj = pool.acquire(); // 工厂新建（不计量）
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(obj)));
    assert_panic_contains(outcome, "weight hook must not re-enter the same pool");

    // 撤防后账本回基线：递归 insert 未入槽、预算零认领。
    let metrics = pool.metrics();
    assert_eq!(metrics.core.idle, 0, "递归 insert 未入槽");
    assert_eq!(metrics.core.borrowed, 0, "借出记账零残留");
    assert_eq!(budget.held(), 0, "字节账本回基线");

    // 池仍可用：钩子第二次运行干净走完，归还件正常入槽并认领预算。
    // （不 push：Vec 增长会重分配抬高 capacity，计量如实跟随真实驻留。）
    let again = pool.acquire();
    drop(again);
    let metrics = pool.metrics();
    assert_eq!(metrics.core.idle, 1, "撤防后归还照常入槽");
    assert_eq!(budget.held(), 8, "撤防后计量按容量认领（8 = capacity）");
}

/// 间接 A→B→A：A 的 weight 钩子触发 B 的计量路径（B.insert），B 的钩子再回到
/// A 的 `insert`——旧单值槽被 B 覆盖后看不到外层 A；活动栈下 A 仍在册，
/// fail-fast。两池账本与预算都回基线。
#[test]
fn indirect_a_b_a_weight_recursion_fails_fast() {
    let budget = Arc::new(ByteBudget::new(1 << 20));
    let a_cell: Arc<OnceLock<Arc<ObjectPool<Vec<u8>>>>> = Arc::new(OnceLock::new());
    let b_cell: Arc<OnceLock<Arc<ObjectPool<Vec<u8>>>>> = Arc::new(OnceLock::new());

    let a_for_b = Arc::clone(&a_cell);
    let pool_b: Arc<ObjectPool<Vec<u8>>> = Arc::new(ObjectPool::with_shared_byte_quota(
        2,
        2,
        || vec![0u8; 8],
        Arc::clone(&budget),
        move |b| {
            let a = a_for_b.get().expect("A 已装配").clone();
            // B 钩子 → A.insert：A 仍在活动栈（旧单值槽只看得到最内层 B）。
            let _ = a.insert(vec![0u8; 4]);
            b.capacity()
        },
    ));
    let b_for_a = Arc::clone(&b_cell);
    let pool_a: Arc<ObjectPool<Vec<u8>>> = Arc::new(ObjectPool::with_shared_byte_quota(
        2,
        2,
        || vec![0u8; 4],
        Arc::clone(&budget),
        move |b| {
            let bb = b_for_a.get().expect("B 已装配").clone();
            // A 钩子 → B.insert：触发 B 的计量（A→B 合法段）。
            let _ = bb.insert(vec![0u8; 8]);
            b.capacity()
        },
    ));
    b_cell.set(Arc::clone(&pool_b)).ok();
    a_cell.set(Arc::clone(&pool_a)).ok();

    let obj = pool_a.acquire();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(obj)));
    assert_panic_contains(outcome, "weight hook must not re-enter the same pool");

    // 归还路径的计量 panic 走 drop_handle 兜底：配额回卷后 payload 原样传播；
    // 两池零入槽、预算零认领（递归 insert 在计量阶段就 fail-fast）。
    assert_eq!(pool_a.metrics().core.idle, 0);
    assert_eq!(pool_b.metrics().core.idle, 0);
    assert_eq!(budget.held(), 0, "两池预算回基线");
}

/// A→B 合法组合（走 insert 深路径）：A 钩子内 B.insert 成功入槽、B 钩子干净
/// 跑完，A 的计量照常完成——活动栈按池身份区分，跨池组合不误报。
#[test]
fn a_hook_may_insert_into_pool_b_legally() {
    let budget = Arc::new(ByteBudget::new(1 << 20));
    let pool_b: Arc<ObjectPool<Vec<u8>>> = Arc::new(ObjectPool::with_shared_byte_quota(
        2,
        2,
        || vec![0u8; 8],
        Arc::clone(&budget),
        |b| b.capacity(),
    ));
    let b_handle = Arc::clone(&pool_b);
    let pool_a: ObjectPool<Vec<u8>> = ObjectPool::with_shared_byte_quota(
        2,
        2,
        || vec![0u8; 4],
        Arc::clone(&budget),
        move |b| {
            // 跨池：A 钩子内 B.insert（B 的钩子嵌套在 A 的执行窗内跑，干净）。
            let outcome = b_handle.insert_report(vec![0u8; 8]);
            assert!(
                matches!(outcome, skeleton_infra::objpool::InsertOutcome::Stored),
                "跨池 insert 应正常入槽"
            );
            b.capacity()
        },
    );

    let obj = pool_a.acquire();
    drop(obj); // 归还路径计量 ⇒ A 钩子跑完
    assert_eq!(pool_a.metrics().core.idle, 1, "A 归还件正常入槽");
    assert_eq!(pool_b.metrics().core.idle, 1, "B 被钩子插入的件入槽");
    assert_eq!(budget.held(), 12, "两池合计 4 + 8 字节");
}

/// panic 恢复：A→B 嵌套计量中 B 的钩子 panic——unwind 逐层弹出 B 与 A 的身份，
/// 两池撤防后照常使用（无脏身份、无幽灵重入误报），预算回基线。
#[test]
fn nested_weight_hook_panic_restores_identity_stack() {
    let budget = Arc::new(ByteBudget::new(1 << 20));
    let b_explodes = Arc::new(AtomicBool::new(true));
    let b_cell: Arc<OnceLock<Arc<ObjectPool<Vec<u8>>>>> = Arc::new(OnceLock::new());

    let b_explodes_for_b = Arc::clone(&b_explodes);
    let pool_b: Arc<ObjectPool<Vec<u8>>> = Arc::new(ObjectPool::with_shared_byte_quota(
        2,
        2,
        || vec![0u8; 8],
        Arc::clone(&budget),
        move |b| {
            // 仅首次 panic（之后干净，用于撤防后可用性验证）。
            if b_explodes_for_b.swap(false, Ordering::SeqCst) {
                panic!("B 钩子注入 panic");
            }
            b.capacity()
        },
    ));
    let b_for_a = Arc::clone(&b_cell);
    let pool_a: ObjectPool<Vec<u8>> = ObjectPool::with_shared_byte_quota(
        2,
        2,
        || vec![0u8; 4],
        Arc::clone(&budget),
        move |b| {
            let bb = b_for_a.get().expect("B 已装配").clone();
            // A 钩子内触发 B 的计量路径；B 钩子 panic ⇒ unwind 逐层弹出。
            let _ = bb.insert(vec![0u8; 8]);
            b.capacity()
        },
    );
    b_cell.set(Arc::clone(&pool_b)).ok();

    let obj = pool_a.acquire();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(obj)));
    assert_panic_contains(outcome, "B 钩子注入 panic");

    // unwind 后两池账本干净（A 归还路径兜底回卷、B insert 的对象随 unwind 销毁）。
    assert_eq!(pool_a.metrics().core.idle, 0);
    assert_eq!(pool_b.metrics().core.idle, 0);
    assert_eq!(budget.held(), 0, "嵌套 panic 后预算回基线");

    // 两池撤防后照常使用：B 钩子已翻旗标干净；A 归还时钩子内的跨池 B.insert
    // 这次干净入槽（8B），A 自身件按 capacity 计量入槽（4B）。
    let a_again = pool_a.acquire();
    drop(a_again);
    assert_eq!(pool_a.metrics().core.idle, 1, "A 撤防后照常入槽");
    assert_eq!(
        pool_b.metrics().core.idle,
        1,
        "B 撤防后 A 钩子的跨池 insert 正常入槽"
    );
    assert_eq!(budget.held(), 12, "A 件 4B + B 件 8B（计量=真实容量）");
}

// ── factory：同池递归 / 跨池组合 ──

/// 同池 factory → acquire：重入链会先耗尽 max 正常配额、再经降级路径无限递归
/// （issue#324）。检查在**进入下一次 factory 之前** fail-fast，且路径③检查
/// panic 前先回卷本路径刚认领的预留（内层与外层账面零残留）。
/// `constructed` 保持「调用次数」口径：只有外层调用计一次，递归调未发生不计。
#[test]
fn same_pool_factory_reentry_fails_fast_and_rolls_back_once() {
    let first_call = AtomicBool::new(true);
    let pool: Arc<ObjectPool<Vec<u8>>> =
        Arc::new_cyclic(|weak: &std::sync::Weak<ObjectPool<Vec<u8>>>| {
            let weak = weak.clone();
            ObjectPool::new(2, 2, move || {
                // 仅首次触发递归（之后 factory 干净，用于撤防后可用性验证）。
                if first_call.swap(false, Ordering::SeqCst) {
                    let live = weak.upgrade().expect("factory 运行期池必然存活");
                    let nested = live.acquire(); // 同池递归面
                    drop(nested);
                }
                vec![0u8; 8]
            })
        });

    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pool.acquire()));
    assert_panic_contains(outcome, "factory must not re-enter the same pool");

    // 账本零残留：外层预留已由 factory-panic 路径回卷，内层预留已由检查路径
    // 回卷（否则 alive 泄漏——这正是「检查必须带回卷」的鉴别点）。
    let metrics = pool.metrics();
    assert_eq!(metrics.constructed, 1, "只有外层 factory 调用计一次");
    assert_eq!(metrics.degraded, 0, "递归调未发生，降级不计");
    assert_eq!(metrics.core.borrowed, 0, "借出记账零残留");
    let quotas = pool.shard_quotas();
    assert!(
        quotas.iter().all(|q| q.alive == 0 && q.borrowed == 0),
        "宇宙预留恰好回滚一次：{quotas:?}"
    );

    // 撤防后可用：factory 第二次运行干净，对象正常交付并入槽。
    let mut again = pool.acquire();
    again.push(7);
    drop(again);
    let metrics = pool.metrics();
    assert_eq!(metrics.core.idle, 1, "撤防后借还照常");
    assert_eq!(metrics.constructed, 2, "第二次 factory 调用计一次");
}

/// 跨池 factory 组合合法：A 的 factory 内借还 B，互不误判。
#[test]
fn factory_may_acquire_from_another_pool() {
    let pool_b: Arc<ObjectPool<Vec<u8>>> = Arc::new(ObjectPool::new(2, 2, || vec![0u8; 4]));
    let b_handle = Arc::clone(&pool_b);
    let pool_a: ObjectPool<Vec<u8>> = ObjectPool::new(2, 2, move || {
        let held = b_handle.acquire(); // 跨池借还（合法组合）
        drop(held);
        vec![0u8; 8]
    });

    let obj = pool_a.acquire();
    drop(obj);
    assert_eq!(pool_a.metrics().core.idle, 1, "A 正常交付并入槽");
    assert_eq!(pool_b.metrics().core.idle, 1, "B 被 factory 借走的件回 B");
}

/// 间接 A→B→A factory 递归 fail-fast：A factory → B.acquire → B factory →
/// A.acquire——A 的 factory 仍在活动栈，借出路径在进入下一次 factory 之前
/// fail-fast，两池预留各自回卷。
#[test]
fn indirect_a_b_a_factory_recursion_fails_fast() {
    let a_cell: Arc<OnceLock<Arc<ObjectPool<Vec<u8>>>>> = Arc::new(OnceLock::new());
    let b_cell: Arc<OnceLock<Arc<ObjectPool<Vec<u8>>>>> = Arc::new(OnceLock::new());

    let a_for_b = Arc::clone(&a_cell);
    let pool_b: Arc<ObjectPool<Vec<u8>>> = Arc::new(ObjectPool::new(2, 2, move || {
        let a = a_for_b.get().expect("A 已装配").clone();
        let held = a.acquire(); // 回到 A 的 acquire：A factory 仍在活动栈
        drop(held);
        vec![0u8; 4]
    }));
    let b_for_a = Arc::clone(&b_cell);
    let pool_a: Arc<ObjectPool<Vec<u8>>> = Arc::new(ObjectPool::new(2, 2, move || {
        let b = b_for_a.get().expect("B 已装配").clone();
        let held = b.acquire(); // A factory → B.acquire（A→B 合法段）
        drop(held);
        vec![0u8; 8]
    }));
    b_cell.set(Arc::clone(&pool_b)).ok();
    a_cell.set(Arc::clone(&pool_a)).ok();

    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pool_a.acquire()));
    assert_panic_contains(outcome, "factory must not re-enter the same pool");

    // 两池调用次数口径：A、B 的 factory 各实际调用一次；递归调未发生不计。
    assert_eq!(pool_a.metrics().constructed, 1);
    assert_eq!(pool_b.metrics().constructed, 1);
    // 两池预留各自回卷：alive/borrowed 全零。
    assert!(
        pool_a
            .shard_quotas()
            .iter()
            .all(|q| q.alive == 0 && q.borrowed == 0),
        "A 账面零残留"
    );
    assert!(
        pool_b
            .shard_quotas()
            .iter()
            .all(|q| q.alive == 0 && q.borrowed == 0),
        "B 账面零残留"
    );
}

/// 并发 factory（不同线程）不互相误判：各线程身份栈独立；factory 内跨池借还
/// 合法。join 收敛后账本守恒（等待纪律：join 确定性收敛，无轮询无 sleep）。
#[test]
fn concurrent_factories_on_different_threads_do_not_misjudge() {
    let helper = Arc::new(ObjectPool::new(8, 8, || vec![0u8; 4]));
    let h_for_factory = Arc::clone(&helper);
    let pool = Arc::new(ObjectPool::new(8, 8, move || {
        let held = h_for_factory.acquire(); // 跨池借还
        drop(held);
        vec![0u8; 16]
    }));

    let mut handles = Vec::new();
    for t in 0..8u32 {
        let pool = Arc::clone(&pool);
        handles.push(std::thread::spawn(move || {
            for i in 0..50u32 {
                let mut obj = pool.acquire();
                obj.push((t + i) as u8);
                drop(obj);
            }
        }));
    }
    for handle in handles {
        handle.join().expect("并发借还不得误报重入 panic");
    }

    let metrics = pool.metrics();
    assert_eq!(metrics.core.borrowed, 0, "join 后零在借");
    assert!(metrics.core.idle <= 8, "Σidle ≤ max");
    assert!(
        metrics.constructed >= 1 && metrics.constructed <= 8,
        "首轮每线程至多各构造一次，之后复用：{}",
        metrics.constructed
    );
}
