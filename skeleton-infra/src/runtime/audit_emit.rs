//! 审计事件流发射面：发射唯一收口 + 实时回调串行派发器（issue#65 主路线①）。
//!
//! 从 runtime 主文件切出的关注面缝（可观测域）：发射点随排空环/入队路径走
//! （调用方在 [`super`]），本域承载 gate 快路径、有界环入账、锁外实时回调与
//! 「回调内重入 dispatch 只录环不再回调」的自指递归封死。事件值面在
//! [`crate::audit`]（宿主可消费的 `AuditEvent`/`AuditEventKind`）。
//!
//! # 实时回调的投递语义（issue#65 主路线①）
//!
//! 实时回调 = **显式串行派发器**：任一时刻至多一个派发者在调用回调（回调闭包
//! `FnMut`，并发调用即数据竞争）。并发 emitter 的事件**入队而非跳过**——回调
//! 在途期间的事件进**有界待投递 FIFO**（上限 `AUDIT_PENDING_CAP`），由在途者
//! 按 `seq` 序在**所有内部锁之外**补投。
//!
//! 两类抑制**意图不同、分别文档化**（禁合并成一句话）：
//!
//! - **并发投递抑制**（本域解决）：回调在途 ⇒ 事件入队待补投，**不丢**；
//!   队列有界 ⇒ 溢出丢最旧并计入**投递丢弃计数**（实时流背压因）。
//! - **同 store 重入抑制**（`AUDIT_CB_IN_FLIGHT`）：回调内重入 dispatch 本
//!   store ⇒ 事件**只录环**、不进回调——封死「回调→dispatch→回调」自指递归
//!   （栈爆），与回灌深度预算同一病理类别。重入事件**不进待投递队列**（补投
//!   它 = 把递归禁令变成排队禁令）。
//!
//! 权威历史仍是环 + `seq`（取证走 `take_events`）；实时流与历史两套丢失证据
//! 分账（环溢出 = 容量因；投递丢弃 = 背压因）。

use std::cell::Cell;
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};

use super::lock;
use super::panic_cause_summary;
use super::{ActionOrigin, ActionRecord, StoreInner, record_depth, temp_drain_frame};
use crate::audit::{AuditCallback, AuditEvent, AuditEventKind, AuditSink};

/// 待投递 FIFO 上限（issue#65 主路线①）：回调在途窗口内的并发 emit 排队上限。
/// 溢出丢**最旧**并计入**投递丢弃计数**（与环溢出分账：环溢出丢历史侧，
/// 投递丢弃丢实时流）。
///
/// # 资源契约（G33-D3，固定常量、无运行时 setter）
///
/// 本上限与用户指定的 ring cap 是**两条独立容量轴**（ring cap 是历史窗容量，
/// 本常量是实时回调在途窗口的队列容量），不能互相解释或替代。单事件静态下界
/// = `size_of::<AuditEvent>() × AUDIT_PENDING_CAP`（`AuditEvent` 是 `Copy` 值，
/// `VecDeque` 的分配/容量可能略高于该下界；峰值内存 ≈ 下界 + 在途回调正在
/// 投递的一件）。修改本常量必须同步：测试镜像常量（`tests/audit_dispatch_delivery.rs`
/// 的 `PENDING_CAP`）、溢出基准臂与 release notes——镜像断言会在不同步时变红。
pub(super) const AUDIT_PENDING_CAP: usize = 1024;

/// 审计实时回调派发状态（issue#65 主路线①）：在途标志 + 有界待投递 FIFO。
///
/// **与审计环分开**：环 = 权威历史（容量因，溢出丢最旧）；本状态 = 实时投递流
/// （背压因，溢出丢最旧并计数）。两套状态互不替代。
///
/// 归属**订阅代次**（`gen`）：订阅被替换即换代次 ⇒ 旧代次排队事件作废
/// （禁泄漏进替换订阅），作废件数计入投递丢弃计数。
pub(super) struct AuditDispatch {
    /// 归属订阅代次（与槽内 `AuditSink::gen` 同步；换代次即作废旧队列）。
    gen: u64,
    /// 在途派发标记：`true` = 有线程持有本代次回调并在**锁外**调用中——此窗口
    /// 内的并发 emit 入 `pending` FIFO（不丢事件）。`false` 且回调已被摘除
    /// （panic fail-closed）⇒ 只录环不投递。
    inflight: bool,
    /// 待投递 FIFO：回调在途期间的并发 emit 事件（**有界**，按 `seq` 序在所有
    /// 内部锁之外补投）。
    pending: VecDeque<AuditEvent>,
}

impl AuditDispatch {
    /// 构造空派发状态（未订阅态：无代次、队列空、无人在途）。
    pub(super) fn new() -> Self {
        Self {
            gen: 0,
            inflight: false,
            pending: VecDeque::new(),
        }
    }
}

thread_local! {
    /// 审计回调在途标记（键 = store_id）：回调内重入 dispatch 的事件只录
    /// 环不再进回调——封死「回调→dispatch→回调」自指递归（栈爆），与回灌深度
    /// 预算同一病理类别。嵌套回调（另一 store）按栈配对（prev 恢复）。
    static AUDIT_CB_IN_FLIGHT: Cell<Option<u64>> = const { Cell::new(None) };
}

/// 审计回调在途守卫：进入置位、离开（含 panic 栈展开）恢复原值。
struct AuditCallbackGuard {
    prev: Option<u64>,
}

impl AuditCallbackGuard {
    fn enter(store_id: u64) -> Self {
        Self {
            prev: AUDIT_CB_IN_FLIGHT.with(|cell| cell.replace(Some(store_id))),
        }
    }
}

impl Drop for AuditCallbackGuard {
    fn drop(&mut self) {
        AUDIT_CB_IN_FLIGHT.with(|cell| cell.set(self.prev.take()));
    }
}

/// 入队事件发射（[`audit_emit`] 的 Enqueued 收口：来源标签 → 回灌深度）。
pub(super) fn audit_enqueued<S, A, Op>(inner: &StoreInner<S, A, Op>, origin: ActionOrigin) {
    let feedback_depth = record_depth(origin);
    audit_emit(inner, AuditEventKind::Enqueued { feedback_depth });
}

/// 订阅换代次（issue#65 主路线①）：派发状态随新代次复位——旧代次排队事件
/// 作废（禁泄漏进替换订阅，作废件数计入投递丢弃计数），在途标记复位（新代次
/// 可自行派发；旧代次在途者凭代次对账自行作废，不覆盖新代次状态）。
pub(super) fn audit_dispatch_reset<S, A, Op>(inner: &StoreInner<S, A, Op>, gen: u64) {
    let mut disp = lock(&inner.audit_dispatch);
    if disp.gen == gen {
        return;
    }
    abandon(&inner.audit_delivery_drops, &mut disp.pending);
    disp.gen = gen;
    disp.inflight = false;
}

/// 审计发射收口（issue#65 主路线①：显式串行派发器）。唯一实现在
/// [`audit_emit_prepared`]；夺租约路径的 `Enqueued` 走
/// [`audit_enqueued_as_lease_winner`]（多一次临时排空帧，见 issue#59）。
///
/// 未订阅 = 一次 gate load 即返；订阅态 = 有界环入账（`seq` 在入环临界区内
/// 分配 ⇒ 环序 = `seq` 序；溢出丢最旧）+ 实时回调**串行派发**：
///
/// - 回调不在途 ⇒ 本线程成为派发者（独占回调，**锁外**调用）；
/// - 回调在途（他线程持有）⇒ 事件**入待投递 FIFO**（有界，溢出丢最旧并计入
///   投递丢弃计数），由在途者按 `seq` 序补投（并发 emit 不丢事件）；
/// - 同 store 重入（回调内 dispatch 本 store）⇒ **只录环**（自指递归封死——
///   与「并发投递抑制」是两种不同意图，见模块文档；此类事件会实时 callback
///   视图产生 seq gap，归因协议见 [`crate::audit::AuditEvent`]——禁把 callback
///   的 gap 单独解释成 ring overflow）。
///
/// 回调**锁外**调用（回调可重入本 store 的一切入口，持锁即死锁）；禁以阻塞锁
/// 替代回调（同 store 重入会死锁）。take/归还窗口内订阅被替换则宁弃旧回调禁
/// 覆盖新槽。
pub(super) fn audit_emit<S, A, Op>(inner: &StoreInner<S, A, Op>, kind: AuditEventKind) {
    audit_emit_prepared(inner, kind, None);
}

/// 夺租约路径的 `Enqueued` 投递（issue#59）：首条被 pop 的记录在**其**
/// `Enqueued` 回调投递期间即构成同栈重入上下文——帧安装与闸判是同一次 load，
/// 故不存在「判闸 false 之后订阅并发装上、回调却无帧」的窗口。归属规则见
/// [`super::temp_drain_frame`]。
pub(super) fn audit_enqueued_as_lease_winner<S, A, Op>(
    inner: &StoreInner<S, A, Op>,
    origin: ActionOrigin,
    first: Option<&ActionRecord<A>>,
) {
    audit_emit_prepared(
        inner,
        AuditEventKind::Enqueued {
            feedback_depth: record_depth(origin),
        },
        first,
    );
}

/// 闸判之后的唯一投递实现：`first = Some` ⇒ 先装临时排空帧（issue#59）再跑
/// 实时回调；帧随本函数返回（含 panic 展开）弹出。
fn audit_emit_prepared<S, A, Op>(
    inner: &StoreInner<S, A, Op>,
    kind: AuditEventKind,
    first: Option<&ActionRecord<A>>,
) {
    if !inner.audit_gate.load(Ordering::Acquire) {
        // 无订阅 = 无回调可跑 ⇒ 不装帧（零订阅稳态 dispatch 热路径零 TLS 操作）。
        return;
    }
    let _temp_frame = first.map(|first| temp_drain_frame(inner.store_id, first));
    // 同 store 重入（回调在本线程在途）：只录环不投递——封死自指递归。
    if AUDIT_CB_IN_FLIGHT.with(Cell::get) == Some(inner.store_id) {
        record(inner, kind);
        return;
    }
    let mut taken: Option<(u64, AuditCallback, AuditEvent)> = None;
    {
        let mut guard = lock(&inner.audit);
        let Some(sink) = guard.as_mut() else {
            return;
        };
        // 代次回绕 fail-closed（G33-D4）：gen 自 1 起分配，0 只可能来自代次
        // 计数器回绕——该世代永不激活（零录环/零投递），禁回绕身份复用。
        // 可读信号 = `AuditStreamState::generation == 0`。
        if sink.gen == 0 {
            return;
        }
        // `seq` 分配与入环同一临界区：并发 emitter 不会出现「先取得 seq、后
        // 入环」的反序；环序 = `seq` 序。原子仍取 Relaxed——序由锁临界区给。
        // seq 空间耗尽 fail-closed（G33-D4）：见 `take_seq_or_fail_closed`。
        let Some(seq) = take_seq_or_fail_closed(inner, sink) else {
            return;
        };
        let event = record_into(sink, seq, kind);
        // 派发状态（锁序：审计环锁 → 派发状态锁，全程一致 ⇒ 无死锁）。
        let mut disp = lock(&inner.audit_dispatch);
        if disp.gen != sink.gen {
            // 派发状态与订阅槽不同步（代次更换）⇒ 旧代次排队事件作废
            // （禁泄漏进替换订阅），作废件数计入投递丢弃计数。
            abandon(&inner.audit_delivery_drops, &mut disp.pending);
            disp.gen = sink.gen;
            disp.inflight = false;
        }
        if disp.inflight {
            // 回调在途（他线程持有）⇒ 事件入待投递 FIFO ⇒ 由在途者补投
            // （并发 emit 不丢事件）。FIFO 满 ⇒ 丢最旧 + 计数。
            if disp.pending.len() >= AUDIT_PENDING_CAP {
                disp.pending.pop_front();
                inner.audit_delivery_drops.fetch_add(1, Ordering::Relaxed);
            }
            disp.pending.push_back(event);
            return;
        }
        if let Some(cb) = sink.notify.take() {
            // 本线程成为在途派发者（独占回调 ⇒ 回调串行调用）。
            disp.inflight = true;
            taken = Some((sink.gen, cb, event));
        }
        // notify 为 None 且非在途 ⇒ 回调已摘除（panic fail-closed）：只录环。
    }
    if let Some((gen, cb, event)) = taken {
        dispatch(inner, gen, cb, event);
    }
}

/// 只录环（不投递）：同 store 重入路径——历史完整、实时流不递归。
/// 代次回绕 fail-closed 与 seq 耗尽 fail-closed 与投递路径同闸（G33-D4）。
fn record<S, A, Op>(inner: &StoreInner<S, A, Op>, kind: AuditEventKind) {
    let mut guard = lock(&inner.audit);
    let Some(sink) = guard.as_mut() else {
        return;
    };
    if sink.gen == 0 {
        return;
    }
    let Some(seq) = take_seq_or_fail_closed(inner, sink) else {
        return;
    };
    record_into(sink, seq, kind);
}

/// 入环记账（`seq` 已在环临界区内分配 ⇒ 环序 = `seq` 序；溢出丢最旧，覆盖
/// 次数计入 `AuditSink::ring_overwrites`——历史窗丢失的独立归因计数，G33-D6）。
fn record_into(sink: &mut AuditSink, seq: u64, kind: AuditEventKind) -> AuditEvent {
    let event = AuditEvent { seq, kind };
    if sink.ring.len() >= sink.cap {
        sink.ring.pop_front();
        sink.ring_overwrites += 1;
    }
    sink.ring.push_back(event);
    event
}

/// seq 分配点（G33-D4 fail-closed）：返回 `None` = seq 空间已耗尽，本事件不得
/// 录环/投递。
///
/// 耗尽判定与分配**同在审计锁临界区内**（调用点两处都在 `inner.audit` 锁内），
/// 故 `fetch_add` 串行执行：首个越过 `u64::MAX` 边界的调用拿到 `prev == MAX`
/// （此时原子已回绕出 0）⇒ 当场把计数器**钉回 `MAX`**（锁内无竞窗，直接
/// store）、置槽内 `seq_exhausted` 标志并落闸。此后：闸落 ⇒ 发射走 gate 快路径
/// 静默；若宿主重订阅重开闸，分配点再次命中 `prev == MAX` 重新 fail-closed
/// （自愈回停机态）——计数器**永不回绕复用**，无需每事件额外开销（一次比较，
/// 与 fetch_add 同一原子）。
fn take_seq_or_fail_closed<S, A, Op>(
    inner: &StoreInner<S, A, Op>,
    sink: &mut AuditSink,
) -> Option<u64> {
    let prev = inner.audit_seq.fetch_add(1, Ordering::Relaxed);
    if prev == u64::MAX {
        inner.audit_seq.store(u64::MAX, Ordering::Relaxed);
        sink.seq_exhausted = true;
        inner.audit_gate.store(false, Ordering::Release);
        return None;
    }
    Some(prev + 1)
}

/// 在途派发者：持回调（独占）**锁外**逐件投递，并按 `seq` 序补投待投递 FIFO
/// （issue#65 主路线①：并发 emit 不丢事件）。
///
/// 回调 panic ⇒ **fail-close 本代次**：回调不归还（摘除）、本代次待投递队列
/// 作废（禁泄漏进替换订阅），计数留痕（禁静默摘除）。
fn dispatch<S, A, Op>(
    inner: &StoreInner<S, A, Op>,
    gen: u64,
    mut cb: AuditCallback,
    mut next: AuditEvent,
) {
    loop {
        // 回调调用在锁外（回调可重入本 store 的一切入口，持锁即死锁）。
        let result = {
            let _guard = AuditCallbackGuard::enter(inner.store_id);
            catch_unwind(AssertUnwindSafe(|| cb(&next)))
        };
        if let Err(payload) = result {
            // 回调 panic：fail-closed 摘除（环照录、dispatch 行为不变——观测面
            // 禁改变被观测者），成因留痕与订阅回调同一纪律（审计回调也是订阅
            // 回调：subscriber_panics / last_cause）。回调**不归还** = 摘除。
            inner.subscriber_panics.fetch_add(1, Ordering::Release);
            // redactor 锁外调用：先克隆放锁，再映射、再取锁存（G32-D13）。
            let redactor = lock(&inner.panic_cause_redactor).clone();
            let cause = panic_cause_summary(&*payload, redactor.as_ref());
            *lock(&inner.subscriber_panic_cause) = Some(cause);
            // 本代次 fail-close：回调**不归还**（= 摘除）+ 待投递队列作废
            // （禁泄漏进替换订阅）。代次已换 ⇒ 不动新代次状态。
            fail_close(inner, gen);
            return;
        }
        // 取下一件待投递事件（锁内）；空 ⇒ 交还回调并结束在途。
        let mut guard = lock(&inner.audit);
        let Some(sink) = guard.as_mut() else {
            // 订阅已关闭（票据 Drop）⇒ 本代次队列作废（禁静默丢）。
            fail_close(inner, gen);
            return;
        };
        if sink.gen != gen {
            // 订阅已被替换：本代次队列随旧代次作废（不投递到替换订阅；旧队列
            // 的作废计数由换代次方记）。
            return;
        }
        let mut disp = lock(&inner.audit_dispatch);
        if disp.gen != gen {
            return;
        }
        match disp.pending.pop_front() {
            Some(ev) => {
                next = ev;
            }
            None => {
                disp.inflight = false;
                if sink.notify.is_none() {
                    sink.notify = Some(cb);
                }
                return;
            }
        }
    }
}

/// 本代次 fail-close：在途标记落闸 + 待投递队列作废（禁泄漏进替换订阅）。
/// 代次已换 ⇒ 不动新代次状态（凭代次对账）。
fn fail_close<S, A, Op>(inner: &StoreInner<S, A, Op>, gen: u64) {
    let mut disp = lock(&inner.audit_dispatch);
    if disp.gen != gen {
        return;
    }
    disp.inflight = false;
    abandon(&inner.audit_delivery_drops, &mut disp.pending);
}

/// 作废待投递队列（禁泄漏进替换订阅）：件数计入投递丢弃计数（禁静默丢）。
fn abandon(drops: &AtomicU64, pending: &mut VecDeque<AuditEvent>) {
    let n = pending.len() as u64;
    pending.clear();
    if n > 0 {
        drops.fetch_add(n, Ordering::Relaxed);
    }
}

/// G33-D4 耗尽策略白盒回归：注入近 MAX 状态。`StoreInner` 的 `audit_seq`/
/// `audit_gen` 计数器是 runtime 模块私有字段——只有本子模块白盒能写，集成
/// 测试够不到（外部 crate 视角），故住本文件。
#[cfg(test)]
mod g33_exhaustion {
    use super::*;
    use crate::runtime::SyncStore;
    use skeleton::{EffectWriter, Infallible, NoFx, Reducer, Store as _};
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    /// 计数 reducer（零效果）：每 dispatch 恰产两事件（Enqueued + Reduced）。
    struct Tick;

    impl Reducer for Tick {
        type State = u64;
        type Action = u64;
        type Op = Infallible;

        fn initial(&self) -> u64 {
            0
        }

        fn reduce(&self, s: &u64, a: u64, _out: &mut EffectWriter<u64, Infallible>) -> u64 {
            s + a
        }
    }

    /// seq 空间耗尽：越界事件 fail-closed（零录环/零投递、标志置位、落闸），
    /// 计数器钉回 `MAX` 禁回绕复用；重订阅重开闸后再次 fail-closed（自愈回
    /// 停机态，身份不复用）。
    #[test]
    fn seq_exhaustion_fails_closed_and_never_wraps() {
        let store = SyncStore::new(Tick, NoFx);
        let hits = Arc::new(AtomicUsize::new(0));
        let ticket = {
            let hits = Arc::clone(&hits);
            store.subscribe_events(16, move |_| {
                hits.fetch_add(1, Ordering::SeqCst);
            })
        };
        assert!(!ticket.stream_state().expect("订阅在").seq_exhausted);

        // 注入近 MAX：本 dispatch 恰好用完整个 seq 空间（MAX-1 与 MAX 两件，
        // 两件都在耗尽前合法入账/投递）。
        store.inner.audit_seq.store(u64::MAX - 2, Ordering::Relaxed);
        store.dispatch(1u64);
        // drain 前快照：历史窗停在耗尽点（两件 MAX-1、MAX 都在环内）。
        let pre_state = ticket.stream_state().expect("订阅在");
        assert_eq!(pre_state.last_seq, Some(u64::MAX), "seq = MAX 是合法终点");
        let first = store.take_events();
        assert_eq!(first.len(), 2, "两件都在耗尽前合法入账");
        assert_eq!(
            first.last().map(|e| e.seq),
            Some(u64::MAX),
            "drain 面与快照一致（环内最新 = MAX）"
        );
        assert_eq!(
            hits.load(Ordering::SeqCst),
            2,
            "耗尽前的实时投递照常（fail-closed 不回溯吞件）"
        );

        // 越界：零录环/零投递 + 标志 + 落闸（读侧 = seq_exhausted）。
        store.dispatch(2u64);
        let state = ticket.stream_state().expect("槽未摘（落闸不摘槽）");
        assert!(state.seq_exhausted, "fail-closed 可读");
        assert_eq!(
            state.last_seq, None,
            "越界件不入环（环已被上一步 drain ⇒ 空；NONE = 零新增的直接证据）"
        );
        assert!(store.take_events().is_empty(), "越界事件不录环");
        assert_eq!(hits.load(Ordering::SeqCst), 2, "越界事件不投递");
        assert_eq!(
            store.inner.audit_seq.load(Ordering::Relaxed),
            u64::MAX,
            "计数器钉回 MAX——禁回绕出 0 复用身份"
        );
        assert!(!store.inner.audit_gate.load(Ordering::Acquire), "闸已落");

        // 重订阅重开闸 ⇒ 分配点再次命中 ⇒ 自愈回 fail-closed（身份不复用）。
        let again = store.subscribe_events(16, |_| {});
        store.dispatch(3u64);
        assert!(store.take_events().is_empty(), "重订阅后仍 fail-closed");
        assert!(again.stream_state().expect("新订阅在").seq_exhausted);
        drop(ticket);
        drop(again);
    }

    /// 代次近 MAX 不提前失败：`gen == MAX` 仍是合法活跃代次（fail-closed 只在
    /// 恰好耗尽后触发，与 seq 侧同一取舍）。
    #[test]
    fn generation_near_max_stays_active() {
        let store = SyncStore::new(Tick, NoFx);
        let stale_hits = Arc::new(AtomicUsize::new(0));
        let stale = {
            let hits = Arc::clone(&stale_hits);
            store.subscribe_events(16, move |_| {
                hits.fetch_add(1, Ordering::SeqCst);
            })
        };
        store.inner.audit_gen.store(u64::MAX - 1, Ordering::Relaxed);
        let current_hits = Arc::new(AtomicUsize::new(0));
        let current = {
            let hits = Arc::clone(&current_hits);
            store.subscribe_events(16, move |_| {
                hits.fetch_add(1, Ordering::SeqCst);
            })
        };
        assert_eq!(
            current.stream_state().expect("MAX 代次在").generation,
            u64::MAX,
            "近 MAX 代次合法激活（不提前 fail-closed）"
        );
        drop(stale); // 代次失配：不碰新流
        store.dispatch(1u64);
        assert!(!store.take_events().is_empty(), "MAX 代次照常录环/投递");
        assert!(
            current_hits.load(Ordering::SeqCst) > 0,
            "MAX 代次实时回调照常"
        );
        assert_eq!(stale_hits.load(Ordering::SeqCst), 0, "旧代次不再命中");
    }

    /// 代次回绕出的 `gen == 0` 世代 fail-closed：订阅装上即静默（零录环/零
    /// 投递），`stream_state().generation == 0` 是宿主可读的耗尽信号；旧代次
    /// 身份绝不复用（0 世代永不激活）。debug 构建下分配点的 `+1` 溢出 panic
    /// 先于本路径（runtime.rs 的 fail-visible 形态），故本测试只在 release 面
    /// 编译运行。
    #[test]
    #[cfg(not(debug_assertions))]
    fn generation_wrap_is_fail_closed_and_never_reactivates() {
        let store = SyncStore::new(Tick, NoFx);
        let hits = Arc::new(AtomicUsize::new(0));
        store.inner.audit_gen.store(u64::MAX, Ordering::Relaxed);
        let wrapped = {
            let hits = Arc::clone(&hits);
            store.subscribe_events(16, move |_| {
                hits.fetch_add(1, Ordering::SeqCst);
            })
        };
        assert_eq!(
            wrapped.stream_state().expect("槽在").generation,
            0,
            "回绕出的 0 代次可见（fail-closed 可读信号）"
        );
        store.dispatch(1u64);
        assert!(store.take_events().is_empty(), "0 世代零录环");
        assert_eq!(hits.load(Ordering::SeqCst), 0, "0 世代零投递");
        drop(wrapped);
    }
}
