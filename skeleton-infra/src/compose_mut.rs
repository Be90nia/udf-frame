//! 原地 reduce 路径（opt-in，**不动 `combine`/`combine_into`**；取舍与实测包络见 ADR 0012）：
//! 根边界 clone 一次作事务，向下传工作副本，嵌套层用 `get_mut` 原地更新——每拍
//! 框架层只做 **一次** 根快照（旧路径是每层一次 `state.clone()`，miss 再乘宽度）。
//!
//! 与旧路径的差别只有状态出参：旧 [`Fragment`](skeleton::Fragment)/
//! [`FragmentInto`](skeleton::FragmentInto) 是 `&S -> S`（每层必须返回新状态 ⇒ 每层
//! 一次整份 clone）；这里是 `&mut S`（子切片原地改，父状态由调用方预先提供工作副本）。
//!
//! 语义边界：
//! - **工作副本隔离**：`get_mut: Fn(&mut PS) -> &mut CS` 只借出本层子切片，兄弟切片
//!   在类型层面不可达（借用检查器证明）；已提交快照从未被借用为 `&mut`。
//! - **无部分提交**：工作副本由 [`transactional_reduce`] 独占持有；reduce panic 时
//!   工作副本随栈展开丢弃，已提交状态不动；效果预算溢出沿用既有契约（`EffectBuf`
//!   溢出 ⇒ store 按全有或全无丢弃返回值、不发布状态）。
//! - **无逐层 clone**：进入工作副本后 miss = 什么都不做（旧路径 miss 要 `state.clone()`）。
//!
//! 用户 reducer 自己的 `&CS -> CS` 构造照旧（事务化只消框架层那一份）——旧 `Reducer`
//! 经 [`BufferedMut`] 即可作原地子件。

use std::marker::PhantomData;
use std::sync::atomic::{AtomicU64, Ordering};

use skeleton::{Effect, EffectBuf, EffectSink, Reducer, SinkLease};

use crate::compose::MapSink;

/// 原地 reduce 的 fragment 契约：状态是调用方持有的**私有工作副本**，本层只改自己的
/// 子切片。
///
/// `State` 只要求 `Send`（不要求 `Clone`）：只有根快照需要 `Clone`，嵌套层不 clone ——
/// 这是本契约与旧 `&S -> S` 形状的本质差别。
pub trait FragmentMut {
    /// 本层状态（根层即根状态）。
    type State: Send;
    /// 同 [`Reducer::Action`]。
    type Action: Send;
    /// 同 [`Reducer::Op`]。
    type Op;

    /// 纯函数纪律同旧路径（禁 IO/时钟/随机/写共享态）：只改 `state` 里属于本层的切片。
    ///
    /// 未路由（miss）时**不动 `state`** 且不产效果——没有 clone，也就没有「克隆原样返回」。
    fn reduce_mut<S>(&self, state: &mut Self::State, action: Self::Action, out: &mut S)
    where
        S: EffectSink<Effect<Self::Action, Self::Op>>;
}

/// 根事务：clone 一次已提交状态得工作副本，原地 reduce 后整体返回（提交点）。
///
/// panic ⇒ 工作副本随栈展开丢弃；效果预算溢出 ⇒ 返回的副本不可发布，store 按既有
/// 「全有或全无」契约丢弃它（语义与旧 `Reducer` 一致）。
#[inline]
pub fn transactional_reduce<F, S>(
    fragment: &F,
    committed: &F::State,
    action: F::Action,
    out: &mut S,
) -> F::State
where
    F: FragmentMut,
    F::State: Clone,
    S: EffectSink<Effect<F::Action, F::Op>>,
{
    // 唯一一次根快照（本拍全部框架层 clone 就这一处）。
    let mut working = committed.clone();
    fragment.reduce_mut(&mut working, action, out);
    working
}

/// 旧 [`Reducer`] → 原地子件的兼容适配器：子 reducer 仍产新状态，这里整体替换工作
/// 副本里的那一份（子自己那一份 clone 保留，只消组合链上每层的框架 clone）。
///
/// 效果时点与旧 [`Buffered`](skeleton::Buffered) 一致：先跑完子 reduce，再逐条转交父
/// sink；预算租约语法相同（溢出沿父链传回）。
#[derive(Clone, Copy)]
pub struct BufferedMut<F> {
    inner: F,
    /// 宽度预算（issue#250）：`None` = 不限（现状）；`Some(cap)` = 子缓冲只借出
    /// min(剩余, cap)，见 [`BufferedMut::with_branch_budget`]。
    branch_cap: Option<usize>,
}

impl<F> BufferedMut<F> {
    /// 包装一个旧 reducer / fragment。
    pub fn new(inner: F) -> Self {
        Self {
            inner,
            branch_cap: None,
        }
    }

    /// 宽度预算（issue#250）：限制本分支子缓冲在父级转交决策前最多暂存 `cap`
    /// 条（借出 min(剩余, cap)，不再全额借出）。超界 = 子缓冲溢出标志沿父链
    /// 传回 ⇒ 整次转换被 store 按全有或全无拒绝（**拒绝语义**，不静默截断、
    /// 不停放——停放归 runtime 回灌深度预算，条数界≠字节界）。不调用 =
    /// 现状（全额借出，路径零改动）。
    pub fn with_branch_budget(mut self, cap: usize) -> Self {
        self.branch_cap = Some(cap);
        self
    }

    /// 取回被包装的件。
    pub fn into_inner(self) -> F {
        self.inner
    }
}

impl<F: Reducer> FragmentMut for BufferedMut<F> {
    type State = F::State;
    type Action = F::Action;
    type Op = F::Op;

    #[inline]
    fn reduce_mut<S>(&self, state: &mut Self::State, action: Self::Action, out: &mut S)
    where
        S: EffectSink<Effect<Self::Action, Self::Op>>,
    {
        // 宽度预算（issue#250）：None = 现状（全额借出）；Some = 部分租借。
        let mut lease = match self.branch_cap {
            None => SinkLease::all(out),
            Some(cap) => SinkLease::upto(out, cap),
        };
        let mut child: EffectBuf<Self::Action, Self::Op> = EffectBuf::new();
        child.set_staging_cap(lease.capacity());
        let next = Reducer::reduce(&self.inner, state, action, &mut child);
        lease.release_unused(child.len());
        lease.drain_map(&mut child, |effect, sink| sink.push(effect));
        *state = next;
    }
}

/// 原地组合器：`get_mut`/`wrap`/`unwrap`/`child`/`lift`，无 `set`（子切片原地改，
/// 不按值交接）。
pub struct CombineMut<PS, PA, PO, CS, CA, CO, G, W, U, C, L, I> {
    get_mut: G,
    wrap: W,
    unwrap: U,
    child: C,
    lift: L,
    route_miss: AtomicU64,
    _slices: PhantomData<(PS, PA, PO, CS, CA, CO)>,
    _lifted: PhantomData<fn() -> I>,
}

impl<PS, PA, PO, CS, CA, CO, G, W, U, C, L, I>
    CombineMut<PS, PA, PO, CS, CA, CO, G, W, U, C, L, I>
{
    /// 路由 miss 读侧（语义同 [`Combine::route_misses`](crate::compose::Combine::route_misses)）：
    /// `unwrap` 返 `None` 即 +1，miss 不做任何状态拷贝。
    pub fn route_misses(&self) -> u64 {
        self.route_miss.load(Ordering::Relaxed)
    }
}

/// 构造 [`CombineMut`]（五闭包/子件具名形态）。
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn combine_mut<PS, PA, PO, CS, CA, CO, G, W, U, C, L, I>(
    get_mut: G,
    wrap: W,
    unwrap: U,
    child: C,
    lift: L,
) -> CombineMut<PS, PA, PO, CS, CA, CO, G, W, U, C, L, I>
where
    G: Fn(&mut PS) -> &mut CS,
    W: Fn(CA) -> PA,
    U: Fn(&PA) -> Option<CA>,
    C: FragmentMut<State = CS, Action = CA, Op = CO>,
    L: Fn(Effect<CA, CO>) -> I,
    I: IntoIterator<Item = Effect<PA, PO>>,
{
    CombineMut {
        get_mut,
        wrap,
        unwrap,
        child,
        lift,
        route_miss: AtomicU64::new(0),
        _slices: PhantomData,
        _lifted: PhantomData,
    }
}

impl<PS, PA, PO, CS, CA, CO, G, W, U, C, L, I> FragmentMut
    for CombineMut<PS, PA, PO, CS, CA, CO, G, W, U, C, L, I>
where
    G: Fn(&mut PS) -> &mut CS,
    W: Fn(CA) -> PA,
    U: Fn(&PA) -> Option<CA>,
    C: FragmentMut<State = CS, Action = CA, Op = CO>,
    L: Fn(Effect<CA, CO>) -> I,
    I: IntoIterator<Item = Effect<PA, PO>>,
    PS: Send,
    PA: Send,
{
    type State = PS;
    type Action = PA;
    type Op = PO;

    #[inline]
    fn reduce_mut<S>(&self, state: &mut PS, action: PA, out: &mut S)
    where
        S: EffectSink<Effect<PA, PO>>,
    {
        let Some(child_action) = (self.unwrap)(&action) else {
            // miss：工作副本不动、零效果——没有 clone。
            self.route_miss.fetch_add(1, Ordering::Relaxed);
            return;
        };
        let mut sink = MapSink::new(out, |effect: Effect<CA, CO>, parent: &mut S| match effect {
            // Emit 回灌是子 action 上浮（wrap 的职责）；Run/Cancel 交显式 lift。
            Effect::Emit(a) => parent.push(Effect::Emit((self.wrap)(a))),
            effect => {
                for lifted in (self.lift)(effect) {
                    parent.push(lifted);
                }
            }
        });
        // 只借出本层子切片：兄弟切片在类型层面不可达（借用检查器）。
        let child_state = (self.get_mut)(state);
        self.child.reduce_mut(child_state, child_action, &mut sink);
    }
}
