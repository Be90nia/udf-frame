//! 异步（信号式）通知档（ADR 0008）：投递口注册表 + 状态版本水位 + 门控投递。
//!
//! 从 runtime 主文件切出的关注面缝（与 local_subs/audit_emit 同体例）：排空环
//! 通知段经 `notify_async` 在同步回调**之前**投递（ADR §4 决策 4——否则同步档
//! 慢订阅者会把异步消费者的可见延迟一并拖后）。零异步订阅者一次 Acquire load
//! 即返（77ns 无订阅锚的守卫）；有订阅者时「取出 → 锁外调用 → 归还」（照抄
//! audit_emit 范式：publish 是宿主代码，持锁调用即死锁），收集缓冲随 StoreInner
//! 跨拍复用（保容量，稳态投影零分配）。载荷 = 单调版本号
//! （拉取式，M1 无事件流 / M5 水位可检出丢拍）；内存 O(异步订阅数)，无队列、
//! 单一复用收集缓冲（容量到订阅数峰值，不随拍增长）。契约面在 `skeleton::notify`。

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};

use skeleton::Subscription;
use skeleton::notify::NotifySink;

use super::StoreInner;
use super::lock;
use super::panic_cause_summary;

/// 投递口槽位：注册表表项。表存 Weak、强引用随票据存活（与跨线程订阅表同构）；
/// `publish` 走 `&self`，槽位免锁。`alive` 是闸回落的一次性裁决：panic 摘除与
/// 票据 Drop 两条摘除路径竞争时，闸计数恰好回落一次（谁先 swap 谁回落）——
/// 没有它，摘除后再 Drop 票据会把闸打到下溢。
pub(super) struct NotifySinkSlot {
    sink: Box<dyn NotifySink>,
    /// 存活闸（issue#73）：**唯一真源**——闸回落的一次性裁决与「是否仍在册」
    /// 共用同一标志（不另立第二套登记表）。`remove_sink` 的
    /// `alive.swap(false, AcqRel)` 同时完成「闸回落恰好一次」与「失活」；
    /// 收集窗与投递窗各复查一次（Acq），失活槽不得进入/留在投递窗口。
    alive: AtomicBool,
}

/// 摘除（panic fail-closed 与票据 Drop 两路径共用）：闸回落恰好一次 + 表 retain。
/// 摘除即时生效：此后不再收到任何投递（同 [`super::Subscription`] 注销语义）。
fn remove_sink(
    slot: &Arc<NotifySinkSlot>,
    table: &Mutex<Vec<Weak<NotifySinkSlot>>>,
    gate: &AtomicUsize,
) {
    if slot.alive.swap(false, Ordering::AcqRel) {
        gate.fetch_sub(1, Ordering::Release);
    }
    let dead = Arc::downgrade(slot);
    lock(table).retain(|w| !Weak::ptr_eq(w, &dead));
}

/// 登记入口（`Notify for SyncStore` 专用）：槽位入表先于闸自增——投递侧闸
/// 判读通过后必经表锁收集，登记序与投递可见序一致。返回票据（Drop = 摘除）。
pub(super) fn register<S>(
    table: &Arc<Mutex<Vec<Weak<NotifySinkSlot>>>>,
    gate: &Arc<AtomicUsize>,
    sink: Box<dyn NotifySink>,
) -> Subscription<S> {
    let slot = Arc::new(NotifySinkSlot {
        sink,
        alive: AtomicBool::new(true),
    });
    lock(table).push(Arc::downgrade(&slot));
    gate.fetch_add(1, Ordering::Release);
    let table = Arc::clone(table);
    let gate = Arc::clone(gate);
    // 存活令牌随闭包持有：表项存 Weak，强引用在票据 Drop（闭包释放）前保 slot
    // 存活——与跨线程订阅票据同一形态。
    let keep_alive = Arc::clone(&slot);
    Subscription::new(move || {
        remove_sink(&slot, &table, &gate);
        drop(keep_alive);
    })
}

/// 排空环异步投递段：有在册投递口时版本推进一位并逐口投递；零订阅一次
/// Acquire load 即返（门控，ADR §5.2：无人订阅期间版本冻结、增减订不回退）。
pub(super) fn notify_async<S, A, Op>(inner: &StoreInner<S, A, Op>) {
    if inner.notify_subs.load(Ordering::Acquire) == 0 {
        return;
    }
    // 复用缓冲，不每拍 collect：原实现 `filter_map(..).collect::<Vec<_>>()` 有
    // 订阅者时每拍一次堆分配（PerfProbe 实测 total = 1.00 alloc/拍）。缓冲挂在
    // StoreInner（排空权独占），跨拍 clear 保容量——稳态投影零分配；每 store
    // 独立，宿主 publish 里回调别的 store 也不共享缓冲。
    // SAFETY: 持排空权（DrainGuard armed 区间）——本函数只由 `drain_owned` 的
    // 通知段调用，排空旗互斥保证 &mut 独占，且引用不逃逸闭包（DrainExclusive
    // 安全纪要）。
    inner.notify_sink_buf.with_mut(|slots| {
        slots.clear();
        {
            // 表锁只覆盖收集窗；投递仍在锁外（publish 是宿主代码，持锁调用即死锁）。
            let sinks = lock(&inner.notify_sinks);
            slots.extend(
                sinks
                    .iter()
                    .filter_map(|w| w.upgrade())
                    // 收集窗过滤已死槽（issue#73）：摘除路径先置 alive=false
                    // 再摘表，收集窗可能撞上「已失活未摘表」的中间态——
                    // 死槽不得进入投递窗口。
                    .filter(|slot| slot.alive.load(Ordering::Acquire)),
            );
        }
        if slots.is_empty() {
            // 闸 stale 的并发摘除窗：表已空——门控语义（无人订阅不推进版本）成立
            return;
        }
        // 版本推进与落位一一对应（版本号 = 状态代数）；Relaxed 足够：版本值经
        // 调用参数出站，消费侧拉取现态自走 state 锁序。
        let version = inner.state_version.fetch_add(1, Ordering::Relaxed) + 1;
        for slot in slots.iter() {
            // 锁外调用（取出→调用→归还）：投递口 panic 归一——fail-closed 摘除后
            // 继续（中毒口每次 dispatch 必再 panic，留表即「每拍必 panic」双重变砖）。
            // 成因留痕与订阅回调 panic 同一纪律（subscriber_panics / last_cause）；
            // panic 的投递不计入 notify_published（成本只计成功投递）。
            // 投递前复查 alive（issue#73）：收集窗之后、投递窗之前票据可能
            // 已注销（remove_sink 先置 alive=false 再摘表）——死槽跳过投递。
            // 竞态边界：通过本次检查的 publish 视为 in-flight，允许在票据
            // Drop 返回后完成（不承诺 quiescent 退订）——契约面见
            // skeleton::notify（去活后不开始新投递，在途可完成）。
            if !slot.alive.load(Ordering::Acquire) {
                continue;
            }
            let published = catch_unwind(AssertUnwindSafe(|| slot.sink.publish(version)));
            match published {
                Ok(()) => {
                    inner.notify_published.fetch_add(1, Ordering::Release);
                }
                Err(payload) => {
                    remove_sink(slot, &inner.notify_sinks, &inner.notify_subs);
                    inner.subscriber_panics.fetch_add(1, Ordering::Release);
                    // redactor 锁外调用：先克隆放锁，再映射、再取锁存（G32-D13）。
                    let redactor = lock(&inner.panic_cause_redactor).clone();
                    let cause = panic_cause_summary(&*payload, redactor.as_ref());
                    *lock(&inner.subscriber_panic_cause) = Some(cause);
                }
            }
        }
        // 每轮投递末尾释放强引用（issue#161）：票据 Drop 后本缓冲是最后一个
        // 强持有者——不在此清空，被退订/被 panic 摘除的 sink 及其捕获图会滞留
        // 到下一次 dispatch（长闲 store 可无限期不清）。`clear` 保容量（稳态
        // 零分配不变）；此刻不持 `notify_sinks` 表锁 ⇒ 最后一个 Arc 的析构
        // 不在表锁内，也不触碰本轮已完成的投递。
        slots.clear();
    });
}
