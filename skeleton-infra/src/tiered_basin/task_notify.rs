//! PR-A FP-1 冻结的纯 std 任务通知原语（契约 V4.0 §2.5.3，Wave 1）。
//!
//! 纯 `std` 实现，不依赖 Tokio；本模块由 `tokio` feature 门控（Wave 2A 的
//! `async_bridge` 事件唤醒路径独占消费，Wave 1 只交付原语与单测）。
//!
//! # 锁与 Waker 纪律（契约 §3.6 预演）
//!
//! 所有 `Waker` 的 clone/drop/wake 一律在 `Mutex` **锁外**执行：锁内只做
//! `Option::take()` 所有权搬移；`wake()` panic 由 `catch_unwind` 截停不扩散
//! （Waker 是用户/库注册的外部回调，wake 重入或 panic 属可恢复面）。

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::task::Waker;

use super::core::lock;

/// 事件唤醒名额预算（槽位 waker 注册上限的纯 std 计数原语）。
///
/// CAS 申请 `held < cap`，失败返回 `None`（不 wrap、不自旋扩容）；归还由
/// [`NotifyBudgetGuard`] Drop 恰好一次 `fetch_sub` 完成（RAII，unwind 安全）。
pub(crate) struct NotifyBudget {
    pub(crate) cap: usize,
    pub(crate) held: AtomicUsize,
}

impl NotifyBudget {
    /// 当前已占名额（`Relaxed` 读数；测试用）。
    #[cfg(test)]
    pub(crate) fn held(&self) -> usize {
        self.held.load(Ordering::Relaxed)
    }
}

/// 名额归还守卫：Drop 时对 [`NotifyBudget::held`] 恰好一次 `fetch_sub(1, AcqRel)`。
///
/// panic unwind 与并发 drop 竞态下均恰好归还一次（T-24 钉死）；usize 不 wrap 由
/// 「每个 guard 构造前恰好一次成功 CAS 加 1」的结构性配对保证。
pub(crate) struct NotifyBudgetGuard {
    budget: Arc<NotifyBudget>,
}

impl Drop for NotifyBudgetGuard {
    fn drop(&mut self) {
        // 结构性配对：本 guard 存在 ⇔ 一次成功 CAS 加 1；fetch_sub 必不下溢。
        self.budget.held.fetch_sub(1, Ordering::AcqRel);
    }
}

/// 槽位通知内联状态（锁保护面；`Waker` 只在锁内被 `take()`/写入，绝不在锁内调用）。
pub(crate) struct NotifyInner {
    pub(crate) waker: Option<Waker>,
    pub(crate) gen: u64,
    pub(crate) reg_id: u64,
    pub(crate) reg_gen: u64,
    pub(crate) gen_exhausted: bool,
}

impl NotifyInner {
    pub(crate) fn new() -> Self {
        Self {
            waker: None,
            gen: 0,
            reg_id: 0,
            reg_gen: 0,
            gen_exhausted: false,
        }
    }

    /// 尝试登记 waker（PR-A 原语级；Wave 2A 注册路径的挂点，T-19/T-20 单测钉死）。
    ///
    /// - 已有有效 waker（另一 `reg_id` 在位）时**拒绝登记**返回 `Err(waker)`，
    ///   绝不覆盖既有 waker（后来者安全走轮询回退）；
    /// - `gen.checked_add(1)` 溢出（`gen == u64::MAX`）时置 `gen_exhausted = true`
    ///   锁存、不回绕不 panic，后续登记恒拒绝（调用方回退轮询，任务照常完成）；
    /// - 成功则 `gen` 加 1、账面 `(reg_id, reg_gen)` 更新并接管 waker。
    ///
    /// 拒绝路径把 waker **原样交还调用方**（锁外由调用方析构），本方法锁内绝不
    /// drop 任何 `Waker`。
    #[cfg(test)]
    pub(crate) fn try_register_waker(
        &mut self,
        reg_id: u64,
        reg_gen: u64,
        waker: Waker,
    ) -> Result<(), Waker> {
        if self.waker.is_some() || self.gen_exhausted {
            return Err(waker);
        }
        match self.gen.checked_add(1) {
            Some(g) => {
                self.gen = g;
                self.reg_id = reg_id;
                self.reg_gen = reg_gen;
                self.waker = Some(waker);
                Ok(())
            }
            None => {
                // u64::MAX 边界锁存：不回绕、不 panic；此后登记恒拒绝（轮询回退）。
                self.gen_exhausted = true;
                Err(waker)
            }
        }
    }
}

/// 带名额守卫的槽位通知块（`try_acquire_block` 产物；drop 即归还名额）。
pub(crate) struct TaskNotifyInner {
    pub(crate) inner: Mutex<NotifyInner>,
    _budget_guard: NotifyBudgetGuard,
}

/// 槽位 waker 登记凭证：Drop 时按字段级 `(reg_id, reg_gen)` 匹配摘除 waker。
///
/// 只有账面仍是**本次登记**的 `(reg_id, reg_gen)` 时才 `take()` 摘除（后来者已
/// 覆盖账面则不动）；摘到的 waker 在锁外析构。绝不阻塞、绝不 panic。
pub(crate) struct NotifyRegistration {
    pub(crate) notify: Arc<TaskNotifyInner>,
    pub(crate) reg_id: u64,
    pub(crate) reg_gen: u64,
}

impl Drop for NotifyRegistration {
    fn drop(&mut self) {
        let taken = {
            let mut inner = lock(&self.notify.inner);
            // 字段级匹配：仅本次登记仍在账面才摘除；waker 只 take 所有权，锁内不 drop。
            if inner.reg_id == self.reg_id && inner.reg_gen == self.reg_gen {
                inner.waker.take()
            } else {
                None
            }
        };
        drop(taken); // 锁外析构 waker
    }
}

/// CAS 申请一个通知块名额：`held < cap` 才加 1（失败 `None`，不 wrap、不自旋）。
///
/// 成功返回的 [`TaskNotifyInner`] 内嵌 [`NotifyBudgetGuard`]，drop 即归还名额。
pub(crate) fn try_acquire_block(budget: &Arc<NotifyBudget>) -> Option<Arc<TaskNotifyInner>> {
    loop {
        let held = budget.held.load(Ordering::Relaxed);
        if held >= budget.cap {
            return None;
        }
        if budget
            .held
            .compare_exchange_weak(held, held + 1, Ordering::AcqRel, Ordering::Relaxed)
            .is_ok()
        {
            return Some(Arc::new(TaskNotifyInner {
                inner: Mutex::new(NotifyInner::new()),
                _budget_guard: NotifyBudgetGuard {
                    budget: Arc::clone(budget),
                },
            }));
        }
    }
}

/// 写终态挂钩点（`write_terminal_once` 锁外位置调用）：取出并唤醒已注册 waker。
///
/// 锁内只 `take()` 所有权；`wake()` 在锁外经 `catch_unwind` 调用——wake panic 被
/// 截停不扩散（绝不污染 worker/调度线程）；`OnceLock` 未初始化（从未注册）为零开销空操作。
pub(crate) fn wake_registered(slot_notify: &OnceLock<Arc<TaskNotifyInner>>) {
    let Some(notify) = slot_notify.get() else {
        return;
    };
    let taken = {
        let mut inner = lock(&notify.inner);
        inner.waker.take()
    };
    if let Some(w) = taken {
        let _ = catch_unwind(AssertUnwindSafe(|| w.wake()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicUsize};
    use std::task::{RawWaker, RawWakerVTable};

    /// 探针 waker 状态：wake/drop 计数、wake 可 panic、回调内对目标互斥锁做
    /// `try_lock` 探针（成功 = 回调发生在该锁外；锁内执行 try_lock 必失败）。
    struct ProbeState {
        wakes: AtomicUsize,
        drops: AtomicUsize,
        panic_on_wake: bool,
        /// 目标互斥锁指针：指向测试持有的 `block.inner`（存活至测试结束；
        /// 回调只可能在测试执行期内触发，指针全程有效）。AtomicPtr 让
        /// ProbeState 保持 Send+Sync（Arc 计量合法），仅以 `&self` 方式 try_lock。
        relock_target: AtomicPtr<Mutex<NotifyInner>>,
        outside_lock_hits: AtomicUsize,
    }

    unsafe fn probe_clone(data: *const ()) -> RawWaker {
        let state = unsafe { Arc::from_raw(data as *const ProbeState) };
        std::mem::forget(Arc::clone(&state)); // clone 增引用计数
        RawWaker::new(Arc::into_raw(state) as *const (), &PROBE_VTABLE)
    }

    /// wake 回调持有调用方移交的引用计数：正常路径由 Arc Drop 释放，panic 路径
    /// 由 unwind 释放（同一所有权语义）。
    unsafe fn probe_wake(data: *const ()) {
        let state = unsafe { Arc::from_raw(data as *const ProbeState) };
        record_outside_lock(&state);
        state.wakes.fetch_add(1, Ordering::Relaxed);
        if state.panic_on_wake {
            panic!("probe wake panic");
        }
    }

    unsafe fn probe_wake_by_ref(data: *const ()) {
        // wake_by_ref 不移交所有权：工作后 forget 保住引用计数
        let state = unsafe { Arc::from_raw(data as *const ProbeState) };
        record_outside_lock(&state);
        state.wakes.fetch_add(1, Ordering::Relaxed);
        std::mem::forget(state);
    }

    unsafe fn probe_drop(data: *const ()) {
        let state = unsafe { Arc::from_raw(data as *const ProbeState) };
        record_outside_lock(&state);
        state.drops.fetch_add(1, Ordering::Relaxed);
    }

    /// 锁外证明：回调执行时目标互斥锁可被本线程 try_lock 成功（锁内执行必失败）。
    fn record_outside_lock(state: &Arc<ProbeState>) {
        // SAFETY：relock_target 指向测试持有的 TaskNotifyInner.inner，回调只在测试
        // 执行期内触发，指针全程有效；只 try_lock（&self）不改目标状态。
        let target = state.relock_target.load(Ordering::Relaxed);
        let ok = unsafe { (*target).try_lock().is_ok() };
        state
            .outside_lock_hits
            .fetch_add(ok as usize, Ordering::Relaxed);
    }

    static PROBE_VTABLE: RawWakerVTable =
        RawWakerVTable::new(probe_clone, probe_wake, probe_wake_by_ref, probe_drop);

    fn probe_waker(
        panic_on_wake: bool,
        relock_target: *const Mutex<NotifyInner>,
    ) -> (Waker, Arc<ProbeState>) {
        let state = Arc::new(ProbeState {
            wakes: AtomicUsize::new(0),
            drops: AtomicUsize::new(0),
            panic_on_wake,
            relock_target: AtomicPtr::new(relock_target.cast_mut()),
            outside_lock_hits: AtomicUsize::new(0),
        });
        let raw = RawWaker::new(
            Arc::into_raw(Arc::clone(&state)) as *const (),
            &PROBE_VTABLE,
        );
        // SAFETY：PROBE_VTABLE 各回调满足 RawWaker 契约（clone 增引用计数，drop 减）。
        (unsafe { Waker::from_raw(raw) }, state)
    }

    fn mk_budget(cap: usize) -> Arc<NotifyBudget> {
        Arc::new(NotifyBudget {
            cap,
            held: AtomicUsize::new(0),
        })
    }

    /// T-01：CAS 并发申请不超 cap；drop guard 恰好归还；计数无 wrap。
    #[test]
    fn task_notify_budget_cap_cas_and_raii_return() {
        let budget = mk_budget(4);
        let max_seen = Arc::new(AtomicUsize::new(0));
        let mut js = Vec::new();
        for _ in 0..16 {
            let (b, m) = (Arc::clone(&budget), Arc::clone(&max_seen));
            js.push(std::thread::spawn(move || {
                for _ in 0..200 {
                    if let Some(block) = try_acquire_block(&b) {
                        drop(block); // guard drop 恰好归还一次
                    }
                    let now = b.held();
                    assert!(now <= 4, "cap 被并发突破: {now}");
                    m.fetch_max(now, Ordering::Relaxed);
                }
            }));
        }
        for j in js {
            j.join().unwrap();
        }
        assert_eq!(
            budget.held(),
            0,
            "guard drop 恰好归还：无泄漏、无 usize wrap"
        );
        assert!(max_seen.load(Ordering::Relaxed) <= 4);

        // 显式耗尽：占满 cap 后第 cap+1 个申请恒 None
        let mut guards = Vec::new();
        for _ in 0..4 {
            guards.push(try_acquire_block(&budget).expect("cap 内申请必成功"));
        }
        assert!(
            try_acquire_block(&budget).is_none(),
            "cap 耗尽必须返回 None"
        );
        drop(guards);
        assert_eq!(budget.held(), 0);
    }

    /// T-02：waker take 在锁内、wake 在锁外（try_lock 探针）；wake panic 被
    /// `catch_unwind` 接住不扩散；二次 wake 无操作。
    #[test]
    fn task_notify_waker_take_outside_lock_and_panic_safe() {
        let budget = mk_budget(8);
        let block = try_acquire_block(&budget).expect("cap 内");
        let target = &block.inner as *const Mutex<NotifyInner>;
        let slot: OnceLock<Arc<TaskNotifyInner>> = OnceLock::new();
        assert!(slot.set(Arc::clone(&block)).is_ok(), "首次 set 必成功");

        // 注册一个 wake 即 panic 的探针 waker（wake 回调内 try_lock 目标锁）
        let (waker, probe) = probe_waker(true, target);
        {
            let mut inner = lock(&block.inner);
            assert!(inner.try_register_waker(7, 1, waker).is_ok());
        }
        // 不 panic 不扩散（catch_unwind 截停）
        wake_registered(&slot);
        assert_eq!(probe.wakes.load(Ordering::Relaxed), 1);
        assert!(
            probe.outside_lock_hits.load(Ordering::Relaxed) >= 1,
            "wake 回调发生在互斥锁外（try_lock 探针）"
        );
        {
            let inner = lock(&block.inner);
            assert!(inner.waker.is_none(), "waker 在锁内 take、锁外使用");
        }
        // 二次调用：waker 已 take，无操作
        wake_registered(&slot);
        assert_eq!(probe.wakes.load(Ordering::Relaxed), 1);
    }

    /// T-19：预置 `gen = u64::MAX` ⇒ 拒绝登记、`gen_exhausted = true` 锁存不回绕
    /// 不 panic；后续（不同 reg_id 的）登记恒拒绝（调用方安全回退轮询）。
    #[test]
    fn pr_b_gen_checked_overflow_latches_and_falls_back_polling() {
        let budget = mk_budget(4);
        let block = try_acquire_block(&budget).expect("cap 内");
        let target = &block.inner as *const Mutex<NotifyInner>;
        // 拒绝路径把 waker 原样交还调用方——测试同样在锁外析构（纪律自洽）
        let err1 = {
            let mut inner = lock(&block.inner);
            inner.gen = u64::MAX; // 预置耗尽边界
            let (waker, _p1) = probe_waker(false, target);
            let r = inner.try_register_waker(1, 1, waker);
            assert!(r.is_err(), "gen 溢出必须拒绝登记");
            assert_eq!(inner.gen, u64::MAX, "不回绕");
            assert!(inner.gen_exhausted, "锁存 gen_exhausted");
            r.err()
        };
        drop(err1); // 锁外析构
        // 后续轮询照常完成的原语面：锁存后任何登记恒拒绝、状态稳定
        let err2 = {
            let mut inner = lock(&block.inner);
            let (waker2, _p2) = probe_waker(false, target);
            let r = inner.try_register_waker(2, 2, waker2);
            assert!(r.is_err());
            assert_eq!(inner.gen, u64::MAX);
            assert!(inner.gen_exhausted);
            assert!(inner.waker.is_none());
            r.err()
        };
        drop(err2);
        // 无 waker 在位：wake_registered 空操作不 panic
        let slot: OnceLock<Arc<TaskNotifyInner>> = OnceLock::new();
        assert!(slot.set(block).is_ok(), "首次 set 必成功");
        wake_registered(&slot);
    }

    /// T-20：已有 `reg_id=A` 有效 waker 时 `reg_id=B` 登记被拒绝（不覆盖 A 的
    /// waker，B 安全走轮询）；`NotifyRegistration` 字段级匹配摘除 + 锁外析构。
    #[test]
    fn pr_b_second_distinct_reg_id_does_not_overwrite_existing_waker() {
        let budget = mk_budget(4);
        let block = try_acquire_block(&budget).expect("cap 内");
        let target = &block.inner as *const Mutex<NotifyInner>;
        let (waker_a, pa) = probe_waker(false, target);
        {
            let mut inner = lock(&block.inner);
            assert!(inner.try_register_waker(1, 5, waker_a).is_ok(), "A 登记");
        }
        let (waker_b, pb) = probe_waker(false, target);
        {
            let mut inner = lock(&block.inner);
            assert!(
                inner.try_register_waker(2, 7, waker_b).is_err(),
                "B 必须被拒绝，不得覆盖 A"
            );
            assert_eq!(inner.reg_id, 1, "账面仍是 A");
            assert_eq!(inner.reg_gen, 5);
        }
        drop(pb); // B 的 waker 已被原样交还并在锁外析构（B 走轮询回退）

        // 不匹配的 registration drop 不得摘除 A 的 waker
        drop(NotifyRegistration {
            notify: Arc::clone(&block),
            reg_id: 2,
            reg_gen: 7,
        });
        {
            let inner = lock(&block.inner);
            assert!(inner.waker.is_some(), "不匹配摘除不得动 A 的 waker");
        }

        // 匹配的 registration drop 在锁外摘除并析构 A 的 waker（try_lock 探针）
        drop(NotifyRegistration {
            notify: Arc::clone(&block),
            reg_id: 1,
            reg_gen: 5,
        });
        assert_eq!(pa.drops.load(Ordering::Relaxed), 1, "摘除的 waker 已析构");
        assert!(
            pa.outside_lock_hits.load(Ordering::Relaxed) >= 1,
            "waker drop 回调发生在互斥锁外（try_lock 探针）"
        );
        assert_eq!(pa.wakes.load(Ordering::Relaxed), 0, "摘除后不再唤醒");

        // 摘除后再登记另一 reg_id 的新 waker 可成功并正常唤醒
        let slot: OnceLock<Arc<TaskNotifyInner>> = OnceLock::new();
        assert!(slot.set(Arc::clone(&block)).is_ok(), "首次 set 必成功");
        let (waker_c, pc) = probe_waker(false, target);
        {
            let mut inner = lock(&block.inner);
            assert!(inner.try_register_waker(3, 9, waker_c).is_ok());
        }
        wake_registered(&slot);
        assert_eq!(pc.wakes.load(Ordering::Relaxed), 1);
    }

    /// T-24（TN 面）：guard 在 panic unwind 与并发 drop 竞态下对 `held` 恰好减 1，
    /// 不双减成负（usize 不 wrap）。
    #[test]
    fn pr_b_budget_guard_raii_exact_once_under_unwind_and_drop_race() {
        let budget = mk_budget(2);
        let outer = try_acquire_block(&budget).expect("第一个名额");
        let r = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let inner = try_acquire_block(&budget).expect("第二个名额");
            let _ = &inner; // guard 活到 panic 展开
            panic!("unwind path");
        }));
        assert!(r.is_err());
        assert_eq!(
            budget.held(),
            1,
            "unwind 路径 guard 恰好归还一次（不减到 0 也不 wrap）"
        );
        drop(outer);
        assert_eq!(budget.held(), 0);

        // 并发 acquire/drop 竞态：终止态 held 恰好为 0
        let stop = Arc::new(AtomicBool::new(false));
        let mut js = Vec::new();
        for _ in 0..8 {
            let (b, st) = (Arc::clone(&budget), Arc::clone(&stop));
            js.push(std::thread::spawn(move || {
                while !st.load(Ordering::Relaxed) {
                    if let Some(block) = try_acquire_block(&b) {
                        drop(block);
                    }
                }
            }));
        }
        for _ in 0..500 {
            let _ = try_acquire_block(&budget);
        }
        stop.store(true, Ordering::Relaxed);
        for j in js {
            j.join().unwrap();
        }
        assert_eq!(budget.held(), 0, "竞态后无泄漏无 wrap");
    }
}
