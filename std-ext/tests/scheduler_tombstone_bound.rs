//! scheduler 域集成测试：取消墓碑的**保留上界与压实摊还**（GitHub issue#251，
//! defects D-251-2）。
//!
//! 契约（#52 阈值清扫 + #109/#123 扫描纪元，#251 验证）：cancel O(1)（只递增
//! 取消代数，不摘堆）；清扫由「上次扫描以来的取消次数 ≥ 16」触发，锁内扫堆
//! 统计**真实**墓碑数，真实数同时过绝对下限与占比阈值（墓碑 × 4 ≥ 堆条目数）
//! 才重建堆（只留 PENDING，摘除批锁外析构）。由此两条可验证性质：
//!
//! - **保留上界**：稳态墓碑 ≤ 堆 1/4（每次清扫按真实占比重建）+ 绝对下限
//!   16 + 距上次驱动点的取消突发。全寿命注册数**不**进任何计数——清理工作量
//!   只随当前堆规模走，不随历史注册总量增长（对照测试
//!   `compaction_threshold_uses_resident_tombstones_not_lifetime_cancels` 钉
//!   过「不用全寿命代数当墓碑数」）；
//! - **压实摊还**：一次 O(n) 重建摘除 ≥ n/4 条 ⇒ 摊还 O(4)/摘除条目；万级
//!   注册/取消后 heap_len 回到 live 水平（观察口 [`Scheduler::heap_len`]，
//!   #251 新增诊断面）。
//!
//! 断言全部确定性（MockClock + 显式 tick，无 sleep）。

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use skeleton::clock::MockClock;
use std_ext::scheduler::Scheduler;

/// 远期 deadline（测量窗口内绝不自然到期，墓碑只能被清扫回收）。
fn far() -> Duration {
    Duration::from_secs(3600)
}

/// 万级注册 + 全量取消：一次 tick 完成全量压实，堆回到空（live 水平）。
#[test]
fn mass_cancel_reclaims_everything_in_bounded_work() {
    let clock = Arc::new(MockClock::new());
    let sched = Scheduler::new(clock);

    const N: usize = 20_000;
    for _ in 0..N {
        sched
            .try_after(far(), || {})
            .expect("未关闸注册必成")
            .detach();
    }
    assert_eq!(sched.live_registrations(), N);
    assert_eq!(sched.heap_len(), N, "注册即入堆（物理条目数）");

    // 全量取消：O(1)/次（代数递增），墓碑全部滞留堆内（突发上界 = 突发量）。
    let handles: Vec<_> = (0..N)
        .map(|_| sched.try_after(far(), || {}).expect("未关闸注册必成"))
        .collect();
    for h in &handles {
        assert!(h.cancel(), "首次取消必成");
    }
    drop(handles);
    assert_eq!(sched.live_registrations(), N, "注册仍在（未退役）");
    assert_eq!(sched.heap_len(), 2 * N, "取消后墓碑全量滞留（懒清扫语义）");

    // 一次 tick：真实墓碑数（N）× 4 ≥ 堆条目数（2N） ⇒ 全量重建。
    let fired = sched.tick();
    assert_eq!(fired, 0, "远期 deadline ⇒ 零点火");
    assert_eq!(
        sched.heap_len(),
        N,
        "墓碑批在单次重建内清空（压实摊还），堆只剩首批 PENDING"
    );
    assert_eq!(sched.live_registrations(), N, "未取消注册不受清扫影响");
    sched.close();
    assert_eq!(sched.heap_len(), 0, "关闸清堆");
}

/// 长寿命高频注册/取消 churn：清理工作量有界——堆条目数在每个检查点都止于
/// 「live + 批内取消突发 + 绝对下限」，且全寿命注册总数（40k）不抬高它。
#[test]
fn sustained_cancel_churn_keeps_heap_bounded() {
    let clock = Arc::new(MockClock::new());
    let sched = Scheduler::new(clock);

    // 一条长寿命周期任务常驻（live 水平 = 1）。
    let ticks = Arc::new(AtomicU32::new(0));
    let t2 = ticks.clone();
    sched
        .try_every(Duration::from_secs(60), move || {
            t2.fetch_add(1, Ordering::SeqCst);
        })
        .expect("常驻周期任务注册必成")
        .detach();

    const BATCH: usize = 512;
    const BATCHES: usize = 40; // 全寿命注册总数 20k + 常驻 1
    for batch in 0..BATCHES {
        for _ in 0..BATCH {
            let h = sched.try_after(far(), || {}).expect("注册必成");
            assert!(h.cancel(), "首次取消必成");
            // 句柄即弃（drop 不再 cancel，幂等）。
        }
        // 每批驱动一次：批内取消突发 ≤ BATCH ⇒ 检查点上界 = live + BATCH + 16 下限余量。
        sched.tick();
        let heap = sched.heap_len();
        let live = sched.live_registrations();
        assert_eq!(live, 1, "常驻任务之外零滞留（额度恰好一次释放）");
        assert!(
            heap <= live + 16 + 4,
            "第 {batch} 批后堆必须已压实到 live 水平（含下限余量）：heap={heap} live={live}"
        );
    }
    // 终态：全寿命数万次注册/取消后，堆仍只有常驻任务一条。
    assert_eq!(sched.heap_len(), 1, "全寿命注册量不抬高稳态堆规模");
    sched.close();
    assert_eq!(sched.heap_len(), 0, "关闸清堆（close 语义不变）");
}
