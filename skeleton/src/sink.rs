//! 效果写入端口与融合写入（ADR-0011 §2.2 / issue#235 二段；#279 G02 REDESIGN 收窄）。
//!
//! **双世界划分（#279 P0-A.4 能力隔离）**：
//!
//! - **窄世界（用户面）**：[`EffectSink`] 只留 `push`/`push_batch`；reducer/fragment
//!   经 [`EffectWriter`](crate::EffectWriter)（只写视图）或本 trait 拿到效果出口。
//!   [`FragmentInto`] 与 mut 路径的 `FragmentMut`（infra `compose_mut` 域）的 sink
//!   bound 是窄世界 ⇒ 用户 mapper 静态只可达只写面。
//! - **强世界（框架 adapter 域）**：预算控制面（额度读数、溢出置位、credit 借还）
//!   收口在 [`StagingEffectSink`]；租借协议（[`SinkLease`]）与缓冲组合器
//!   （[`Buffered`]、`compose` 域的缓冲 combine）只在持有真实
//!   [`EffectBuf`](crate::EffectBuf) 的框架层运行，经 [`BridgedInto`]/[`BridgedMut`]
//!   桥接 trait 挂载。
//!
//! 融合写入：根 sink 直接落到 runtime 的 staged 缓冲，嵌套层只叠加静态映射适配器
//! （不装箱、不分配、不加锁）。旧实现经 [`Buffered`] 适配器进入融合树（保留旧效果
//! 回调的时点）。
//!
//! **纯映射约束**（opt-in 契约，类型系统不能证明）：融合路径的映射闭包不做 IO、
//! 不写共享态、不依赖「回调在子 reduce 之后」这一时序；映射 panic 仍让根 transition
//! 整体失败，框架**不**回滚映射闭包自行产生的外部副作用。
//!
//! **对象安全**：[`EffectSink`] 带方法级泛型 ⇒ 不承诺 `dyn` 兼容；旧 `Fragment`
//! 仍可 dyn。

use crate::{Effect, EffectBuf, EffectWriter, Fragment};

/// 效果写入端口（静态分派；#279 收窄后的**只写面**）。
///
/// 能力边界（G02 P0-A.4）：本 trait 是用户 mapper / 融合 fragment 可达的全部效果
/// 出参能力——预算控制面（额度读数、溢出置位、credit 借还）不在本 trait 上，
/// 见 [`StagingEffectSink`]。
pub trait EffectSink<E> {
    /// 写一条效果（写入序 = 转发序）。
    fn push(&mut self, effect: E);

    /// 批量写入：默认逐条 [`Self::push`]；根 `EffectBuf` 覆写为真正的批量路径。
    ///
    /// 实测（#237 公平基准，2026-11-27）：收益来自 **`reserve` 把多次扩容压成一次**，
    /// 不是省逐条判断——容量已够时 k≥64 快 9~11%、k≤4 慢 29~100%（固定开销 ≈3 ns）；
    /// 容量不足时 k≥16 快 26~62%。根实现内置选路：小批量且容量已够走逐条，否则走
    /// 快照 + `reserve`。**极小批量请直接 `push`**。`size_hint` 只用于选路与预留，
    /// 正确性不依赖它（ADR-0011 §6）。
    fn push_batch<I>(&mut self, effects: I)
    where
        I: IntoIterator<Item = E>,
    {
        for effect in effects {
            self.push(effect);
        }
    }
}

/// 根适配器：`EffectBuf` 本身就是根 sink（等价于设计里的 `EffectBufSink`，少一个
/// newtype）。
impl<A, Op> EffectSink<Effect<A, Op>> for EffectBuf<A, Op> {
    fn push(&mut self, effect: Effect<A, Op>) {
        EffectBuf::push(self, effect);
    }

    fn push_batch<I>(&mut self, effects: I)
    where
        I: IntoIterator<Item = Effect<A, Op>>,
    {
        EffectBuf::push_batch(self, effects);
    }
}

/// 只写视图的 sink 面：融合路径（[`FragmentInto`] / `combine_into!`）得以流经
/// [`EffectWriter`](crate::EffectWriter)——reducer 拿到 writer 时，融合组合产物
/// 直接把效果写进视图（零成本转发到权威缓冲）。
impl<A, Op> EffectSink<Effect<A, Op>> for EffectWriter<'_, A, Op> {
    fn push(&mut self, effect: Effect<A, Op>) {
        EffectBuf::push(self.buf, effect);
    }

    fn push_batch<I>(&mut self, effects: I)
    where
        I: IntoIterator<Item = Effect<A, Op>>,
    {
        EffectBuf::push_batch(self.buf, effects);
    }
}

/// 预算控制面（框架内部，受控 adapter 域，G02 REDESIGN / issue#279）：
/// staging 额度租借协议的宿主 trait——[`EffectSink`] 的控制方法在此**显式收口**。
///
/// **能力边界**：用户 reducer / [`FragmentInto`] 实现只拿到 [`EffectSink`]
/// （push / push_batch），预算控制（额度读数、溢出置位、credit 借还）静态
/// 不可达；本 trait 只由框架 adapter（[`SinkLease`]、`Buffered`、组合器）在
/// 持有完整控制面的类型上使用。overflow latch 单调：只能置位
/// （[`Self::mark_overflowed`]），复位只在框架层（[`EffectBuf::clear`]），
/// 用户面无入口。
///
/// 翻转注记（#279 迁移清单/H2，2026-12-18 已落）：四方法已自 [`EffectSink`]
/// 移入本 trait，本 trait 是唯一的控制面入口。
pub trait StagingEffectSink<E>: EffectSink<E> {
    /// 当前可用额度：`None` = 不限、`Some(0)` = 精确零额度（语义同
    /// [`EffectBuf::remaining_limit`]）。
    fn remaining(&self) -> Option<usize>;

    /// 标记「本段已溢出」——整次转换将被框架按全有或全无原子拒绝；latch
    /// 单调置位，复位只在框架层。
    fn mark_overflowed(&mut self);

    /// 预留 `want` 条额度，返回**实际借到**的条数（有限额度下 ≤ `want`）。
    fn reserve_staging(&mut self, want: usize) -> usize;

    /// 归还 `n` 条额度（与 [`Self::reserve_staging`] 配对；checked 记账，
    /// saturating 不 wrap）。
    fn release_staging(&mut self, n: usize);
}

/// 根适配器的控制面半边：[`EffectBuf`] 同时实现 [`EffectSink`]（写入面）与
/// 本 trait（预算控制面）——翻转后写入面仍是唯一用户可达半边。
impl<A, Op> StagingEffectSink<Effect<A, Op>> for EffectBuf<A, Op> {
    fn remaining(&self) -> Option<usize> {
        self.remaining_limit()
    }

    fn mark_overflowed(&mut self) {
        EffectBuf::mark_overflowed(self);
    }

    fn reserve_staging(&mut self, want: usize) -> usize {
        EffectBuf::reserve_staging(self, want)
    }

    fn release_staging(&mut self, n: usize) {
        EffectBuf::release_staging(self, n);
    }
}
/// 额度租约（RAII）：从 sink 借出**全部剩余额度**，逐条归还；`Drop` 归还剩余。
///
/// 隐藏协作面的唯一正确用法——手写 `reserve_staging`/`release_staging` 配对会在
/// panic 展开时漏还，留下被永久缩小的缓冲。
pub struct SinkLease<'a, S: StagingEffectSink<E>, E> {
    sink: &'a mut S,
    /// 尚未归还的 credits（`None` = 不限额度：租约是空操作）。
    reserved: Option<usize>,
    _e: core::marker::PhantomData<fn(E)>,
}

impl<'a, S, E> SinkLease<'a, S, E>
where
    S: StagingEffectSink<E>,
{
    /// 借出 sink 当前的**全部**剩余额度。
    pub fn all(sink: &'a mut S) -> Self {
        let reserved = sink.remaining().map(|r| sink.reserve_staging(r));
        Self {
            sink,
            reserved,
            _e: core::marker::PhantomData,
        }
    }

    /// 借出**不超过 `cap`** 条额度（部分租借；宽度预算，issue#250）：实际借出量 =
    /// 父 sink 剩余额度与 `cap` 取小；父 sink 不限额度时借出 `cap`（记账空转）。
    ///
    /// 与 [`SinkLease::all`] 的差别只在借出量：宽度预算用它把「本分支子缓冲」的
    /// 上限从全部剩余额度收紧到 `cap`——单个分支在父级转交决策前最多累积 `cap`
    /// 条，不能吃掉整段暂存预算（D-250-1：子缓冲全额借出 ⇒ 宽度相关峰值）。
    /// RAII 语义同 [`SinkLease::all`]：panic 展开也归还剩余 credits。
    pub fn upto(sink: &'a mut S, cap: usize) -> Self {
        let reserved = sink
            .remaining()
            .map(|r| sink.reserve_staging(r.min(cap)))
            .unwrap_or(cap);
        Self {
            sink,
            reserved: Some(reserved),
            _e: core::marker::PhantomData,
        }
    }

    /// 借出的额度：子缓冲应以此为自己的上限（`None` = 不限、`Some(0)` = 精确零）。
    pub fn capacity(&self) -> Option<usize> {
        self.reserved
    }

    /// 子层只用了 `used` 条 ⇒ 归还多余额度。
    ///
    /// **checked 记账（G02，issue#279）**：`used` 超出借出额度 = 协议违规，
    /// debug 面 assert 红；release 构建按 clamp 静默收口（fail-safe，不超发、
    /// 不 wrap）——与 `StagingLease::release_unused`（同 crate EffectBuf 侧租约）同一纪律。
    pub fn release_unused(&mut self, used: usize) {
        if let Some(reserved) = self.reserved {
            debug_assert!(
                used <= reserved,
                "子层用了 {used} 条，超出借出额度 {reserved}"
            );
            let extra = reserved.saturating_sub(used);
            self.sink.release_staging(extra);
            self.reserved = Some(used.min(reserved));
        }
    }

    /// 转交一条之前调用：归还一个 credit（父 sink 可写额度 +1）。
    ///
    /// 零额度（`reserved == Some(0)`）时是 no-op：额度未借出不得返还，
    /// 重复调用不得超发（gh-283 / ADR-0011 硬预算守恒）。
    pub fn release_one(&mut self) {
        if let Some(reserved) = self.reserved {
            if reserved > 0 {
                self.sink.release_staging(1);
                self.reserved = Some(reserved.saturating_sub(1));
            }
        }
    }

    /// 逐条把子缓冲转交给 sink：每 pop 一条先 [`Self::release_one`]，再调 `mapper`
    /// （mapper 拿到的是 sink 的可写借用）——fan-out 不能借用子缓冲尚未释放的槽位。
    ///
    /// 子缓冲曾溢出 ⇒ 把溢出事实传回 sink（整段由框架原子拒绝，不静默截断）。
    pub fn drain_map<CE, CO, F>(&mut self, child: &mut EffectBuf<CE, CO>, mut mapper: F)
    where
        F: FnMut(Effect<CE, CO>, &mut S),
    {
        while let Some(effect) = child.pop_front() {
            self.release_one();
            mapper(effect, self.sink);
        }
        if child.overflowed() {
            self.sink.mark_overflowed();
        }
    }

    /// 借用的 sink（调用方**已自行**归还相应 credits 时用）。
    pub fn sink(&mut self) -> &mut S {
        self.sink
    }
}

impl<S: StagingEffectSink<E>, E> Drop for SinkLease<'_, S, E> {
    fn drop(&mut self) {
        // RAII：panic 展开也必须归还剩余 credits。
        if let Some(reserved) = self.reserved.take() {
            self.sink.release_staging(reserved);
        }
    }
}

/// 融合写入的 fragment：`reduce_into` 把效果直接写进**泛型 sink**（静态分派）。
///
/// 与旧 [`Fragment`] 的差别只有效果出参的类型：旧形态钉死 `&mut EffectBuf`，
/// 新形态接受任意 [`EffectSink`]——于是嵌套层可以只叠加静态映射、不建中间缓冲。
/// 翻转后（#279）本 trait 是只写视图 trait：新形态接受任意只写 sink（含
/// [`EffectWriter`](crate::EffectWriter) 视图）；预算控制面见 [`StagingEffectSink`]，
/// 强世界桥接见 [`BridgedInto`]。
pub trait FragmentInto {
    /// 同 [`Fragment::State`]
    type State: Clone + Send;
    /// 同 [`Fragment::Action`]
    type Action: Send;
    /// 同 [`Fragment::Op`]
    type Op;

    /// 纯函数纪律同 [`Fragment::reduce`]（禁 IO/时钟/随机/写共享态）。
    fn reduce_into<S>(&self, state: &Self::State, action: Self::Action, out: &mut S) -> Self::State
    where
        S: EffectSink<Effect<Self::Action, Self::Op>>;
}

/// 旧 [`Fragment`] → [`FragmentInto`] 的显式适配器。
///
/// 保留旧 `reduce` 与效果回调的**时点**：先跑完子 `reduce`，再逐条转交给父 sink
/// （走「有界兼容缓冲」——子缓冲上限 = 父 sink 的剩余额度，溢出沿父链传回）。
pub struct Buffered<F> {
    inner: F,
    /// 宽度预算（issue#250）：`None` = 不限（现状）；`Some(cap)` = 子缓冲只借出
    /// min(剩余, cap)，见 [`Buffered::with_branch_budget`]。
    branch_cap: Option<usize>,
}

impl<F> Buffered<F> {
    /// 包装一个旧 fragment / reducer。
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

    /// 取回被包装的 fragment。
    pub fn into_inner(self) -> F {
        self.inner
    }
}

/// 强世界桥接（静态域）：`reduce_into` 拿**受控 sink**（含预算控制面）。
///
/// 与窄面 [`FragmentInto`] 的差别只有 sink bound：本 trait 的实现体可执行预算
/// 租借协议（[`SinkLease`]），故只有框架 adapter（[`Buffered`]、缓冲 `combine`）
/// 实现它；采用方代码不可达（`StagingEffectSink` 实现全部在框架内）。
pub trait BridgedInto {
    /// 同 [`Fragment::State`]
    type State: Clone + Send;
    /// 同 [`Fragment::Action`]
    type Action: Send;
    /// 同 [`Fragment::Op`]
    type Op;

    /// 纯函数纪律同 [`Fragment::reduce`]（禁 IO/时钟/随机/写共享态）。
    fn reduce_into<S>(&self, state: &Self::State, action: Self::Action, out: &mut S) -> Self::State
    where
        S: StagingEffectSink<Effect<Self::Action, Self::Op>>;
}

/// 强世界桥接（原地域）：`reduce_mut` 拿**受控 sink**（含预算控制面）。
///
/// 与窄面 `FragmentMut`（infra `compose_mut` 域）的差别只有 sink bound：实现体
/// 可执行预算租借协议；只有框架 adapter（`BufferedMut`）实现它。
pub trait BridgedMut {
    /// 本层状态（根层即根状态）。
    type State: Send;
    /// 同 [`Reducer::Action`](crate::Reducer::Action)
    type Action: Send;
    /// 同 [`Reducer::Op`](crate::Reducer::Op)
    type Op;

    /// 纯函数纪律同原地路径（禁 IO/时钟/随机/写共享态）：只改 `state` 里属于
    /// 本层的切片。
    fn reduce_mut<S>(&self, state: &mut Self::State, action: Self::Action, out: &mut S)
    where
        S: StagingEffectSink<Effect<Self::Action, Self::Op>>;
}

impl<F: Fragment> BridgedInto for Buffered<F> {
    type State = F::State;
    type Action = F::Action;
    type Op = F::Op;

    fn reduce_into<S>(&self, state: &Self::State, action: Self::Action, out: &mut S) -> Self::State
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
        let next = self
            .inner
            .reduce(state, action, &mut EffectWriter::from(&mut child));
        lease.release_unused(child.len());
        lease.drain_map(&mut child, |effect, sink| sink.push(effect));
        next
    }
}
