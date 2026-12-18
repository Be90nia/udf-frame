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
//! - **无部分提交（分层保证，契约见 [`transactional_reduce`]，#328 §2）**：工作
//!   副本由 [`transactional_reduce`] 独占持有；reduce panic 时工作副本随栈展开
//!   丢弃，已提交状态不动。**效果层不由此 helper 回滚**——sink 是否可撤销由
//!   sink 自身决定（立即执行的 sink 无法撤回）；「状态+效果整拍原子发布」只在
//!   SyncStore 集成面成立（根 `EffectBuf` 暂存 + 溢出/panic 边界 + 发布闸）。
//!   效果预算溢出沿用既有契约（`EffectBuf` 溢出 ⇒ store 按全有或全无丢弃返回值、
//!   不发布状态）。
//! - **无逐层 clone**：进入工作副本后 miss = 什么都不做（旧路径 miss 要 `state.clone()`）。
//!
//! 用户 reducer 自己的 `&CS -> CS` 构造照旧（事务化只消框架层那一份）——旧 `Reducer`
//! 经 [`BufferedMut`] 即可作原地子件。

use std::marker::PhantomData;
use std::sync::atomic::{AtomicU64, Ordering};

use skeleton::{
    BridgedMut, Effect, EffectBuf, EffectSink, EffectWriter, Reducer, SinkLease, StagingEffectSink,
};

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
/// 保证**分层**，不能合并成一句「全事务回滚」（#328 §2/§3）：
///
/// 1. **helper 自身（状态工作副本事务）**：`committed` 从未被 `&mut` 借用，输入
///    状态不可变；panic 时工作副本随栈展开丢弃、不返回 ⇒ 已提交状态不动。
///    `F::State: Clone` 只在根层要求（嵌套 [`FragmentMut`] 的 State 不要求）；
///    根快照 clone panic 发生在任何 `reduce_mut` 改状态/产效果之前。
/// 2. **[`EffectSink`]（效果回滚归 sink）**：本 helper **不**回滚已 push 的效果，
///    也不查询通用 sink 的 overflow——`EffectSink::push` 允许实现为立即外部写入，
///    trait 不要求可撤回缓冲。接到立即执行型 sink 后宣称「事务回滚」是契约误用：
///    panic 前已 push 的外部副作用不会被撤销（边界测试见
///    `tests/g52_panic_oracle.rs`）。
/// 3. **SyncStore 集成面（整拍原子发布）**：store 的根 Reducer 收到的是本地
///    `EffectBuf`，reduce 成功返回后 store 先查溢出再发布状态、转发效果；reducer
///    panic 或根缓冲溢出 ⇒ 整段（状态+效果）不发布。这是 **store + staged sink**
///    提供的保证，不是泛型 helper 或 trait 的普遍保证。
///
/// **直接调用方契约**：使用可 staging 的 sink（如 [`EffectBuf`]），reduce 正常
/// 返回后**先查 [`EffectBuf::overflowed`] 再发布**——本 helper 不拒收、不丢弃
/// 返回的工作副本（不返回 `Result`），「不可发布」的裁决是调用方责任：
///
/// ```
/// use skeleton::{Effect, EffectBuf, EffectId, EffectSink};
/// use skeleton_infra::compose_mut::{FragmentMut, transactional_reduce};
///
/// struct Counter;
///
/// impl FragmentMut for Counter {
///     type State = u32;
///     type Action = u32;
///     type Op = u64;
///
///     fn reduce_mut<S>(&self, state: &mut u32, action: u32, out: &mut S)
///     where
///         S: EffectSink<Effect<u32, u64>>,
///     {
///         *state += action;
///         out.push(Effect::Run { id: EffectId::new(u64::from(action)), op: u64::from(action) });
///     }
/// }
///
/// let committed = 10u32;
/// let mut buf: EffectBuf<u32, u64> = EffectBuf::new();
/// buf.set_staging_cap(Some(4));
///
/// let working = transactional_reduce(&Counter, &committed, 2, &mut buf);
/// // 发布闸在调用方：先查溢出，只有干净才提交工作副本、转交效果。
/// assert!(!buf.overflowed());
/// assert_eq!(working, 12); // …提交点（此处直接作发布值演示）
/// ```
///
/// **不嵌套**：本 helper 是根事务边界——嵌套 `FragmentMut` 内再调用会另开一次
/// 快照并额外 clone（「一次外层调用的框架快照」限定，#328 §1）；嵌套层只经
/// [`CombineMut`] 的 `get_mut` 借出切片原地改。
///
/// 根状态缺 `Clone` 在装配点拒绝（嵌套层不受影响）：
///
/// ```compile_fail
/// use skeleton::{Effect, EffectBuf, EffectSink, Infallible};
/// use skeleton_infra::compose_mut::{FragmentMut, transactional_reduce};
///
/// struct NotClone { n: u32 } // 故意不实现 Clone
///
/// struct Frag;
///
/// impl FragmentMut for Frag {
///     type State = NotClone;
///     type Action = u32;
///     type Op = Infallible;
///     fn reduce_mut<S>(&self, _: &mut NotClone, _: u32, _: &mut S)
///     where
///         S: EffectSink<Effect<u32, Infallible>>,
///     {
///     }
/// }
///
/// let c = NotClone { n: 0 };
/// let mut out: EffectBuf<u32, Infallible> = EffectBuf::new();
/// let _ = transactional_reduce(&Frag, &c, 1, &mut out); // E0277：NotClone: Clone 不成立
/// ```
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

/// 旧 [`Reducer`] → 原地子件的**强世界**兼容适配器（#279 案乙）：子 reducer 仍产
/// 新状态，这里整体替换工作副本里的那一份（子自己那一份 clone 保留，只消组合链上
/// 每层的框架 clone）。
///
/// 效果时点与旧 [`Buffered`](skeleton::Buffered) 一致：先跑完子 reduce，再逐条转交父
/// sink；预算租约协议相同（溢出沿父链传回，[`StagingEffectSink`]）。窄视图世界的
/// mut 树（`combine_mut` 链）挂载走 [`TreeRoot`](crate::compose::TreeRoot)（其树世界
/// 根缓冲承载本租约协议，最终转交由根 cap 兜底）。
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

impl<F: Reducer> BridgedMut for BufferedMut<F> {
    type State = F::State;
    type Action = F::Action;
    type Op = F::Op;

    #[inline]
    fn reduce_mut<S>(&self, state: &mut Self::State, action: Self::Action, out: &mut S)
    where
        S: StagingEffectSink<Effect<Self::Action, Self::Op>>,
    {
        // 宽度预算（issue#250）：None = 现状（全额借出）；Some = 部分租借。
        let mut lease = match self.branch_cap {
            None => SinkLease::all(out),
            Some(cap) => SinkLease::upto(out, cap),
        };
        let mut child: EffectBuf<Self::Action, Self::Op> = EffectBuf::new();
        child.set_staging_cap(lease.capacity());
        let next = Reducer::reduce(
            &self.inner,
            state,
            action,
            &mut EffectWriter::from(&mut child),
        );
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
    /// 路由 miss 读侧：本实例收到 action 后 `unwrap` 返回 `None` 的**累计尝试
    /// 次数**（`Relaxed` 单调诊断计数），语义同
    /// [`Combine::route_misses`](crate::compose::Combine::route_misses) 的 #327
    /// 统一释义——是「未命中尝试数」，**不是确认的路由 bug 数**：父层探测式把
    /// 同一 action 送进 N 个子分片时，非目标分支的正常未命中同样计入（每拍至多
    /// N−1 次），判读对照路由模型与预期 miss 基线。miss 不做任何状态拷贝、不产
    /// 效果；命中路径零原子操作。计数随实例：重建产物即清零，跨 dispatch 累计就
    /// 把链装配一次持有。`Relaxed` 读数不与状态/效果迁移构成同一原子快照，也不
    /// 构成并行 dispatch 承诺。
    pub fn route_misses(&self) -> u64 {
        self.route_miss.load(Ordering::Relaxed)
    }
}

/// 构造 [`CombineMut`]（五闭包/子件具名形态）。
///
/// # EffectId 命名空间（#163 纪律，#328 §5：具名函数形态手动声明）
///
/// `combine_mut` 是具名函数而非宏——没有 `namespaces:` 臂；效果 ID 区间用公开
/// const validator 手动声明（可整段复制进采用方装配文件）：
///
/// ```
/// use skeleton::{EffectNamespace, validate_effect_namespaces};
///
/// // Run 与 Cancel 共用同一 id 空间 ⇒ 每个子件一个区间；区间**含两端**。
/// const _: () = assert!(
///     matches!(
///         validate_effect_namespaces(&[
///             EffectNamespace::new("timer", 0, 999),
///             EffectNamespace::new("http", 1000, 1999),
///         ]),
///         Ok(())
///     ),
///     "子件效果 ID 区间重叠或倒置——独立子件不自动可组合",
/// );
/// ```
///
/// 与宏路径同样的纪律：**不自动重编号、不 hash、不改 `EffectId` 表示**；声明
/// 完备性不能自动验证——漏声明某个会产生 Run/Cancel 的子件不会报错，组合者
/// 自担人工协调责任。`route_misses` 释义跟随 #327：`unwrap=None` 的未命中尝试
/// 数（实例级 `Relaxed` 诊断读数），不是确认的路由 bug 数。
///
/// 状态参数只要求 `Send`（不要求 `Clone`——嵌套层零 clone 是本路径的取舍）；
/// 非 `Send` 状态在装配点拒绝（根 Reducer 的 `Send + Sync` 再由
/// `SyncStore` 界收紧，闭包/子件的
/// auto-trait 由具体泛型成员决定）：
///
/// ```compile_fail
/// use std::rc::Rc;
/// use skeleton::{Effect, EffectSink};
/// use skeleton_infra::compose_mut::{FragmentMut, combine_mut};
///
/// struct Leaf;
///
/// impl FragmentMut for Leaf {
///     type State = u32;
///     type Action = u32;
///     type Op = u64;
///     fn reduce_mut<S>(&self, s: &mut u32, a: u32, _out: &mut S)
///     where
///         S: EffectSink<Effect<u32, u64>>,
///     {
///         *s += a;
///     }
/// }
///
/// #[derive(Debug)]
/// struct Shared { n: u32 }
///
/// #[derive(Debug)]
/// struct Parent { probe: Rc<()>, child: Shared } // Rc ⇒ !Send
///
/// let parent = Parent { probe: Rc::new(()), child: Shared { n: 0 } };
/// let mut parent = parent;
/// let frag = combine_mut(
///     |p: &mut Parent| &mut p.child,
///     std::convert::identity,
///     |a: &u32| Some(*a),
///     Leaf,
///     std::iter::once,
/// ); // E0277：PS = Parent 含 Rc ⇒ !Send，违反 PS: Send
/// let _ = frag;
/// ```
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
