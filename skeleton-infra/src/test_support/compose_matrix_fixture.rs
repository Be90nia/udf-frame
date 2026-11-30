//! 组合矩阵共享夹具（issue#238 P0「可归因基线」的承重件）：**只测量、不改执行逻辑**。
//!
//! 不编进 lib（`src/test_support/mod.rs` 只声明 `guard`）：由测试/基准目标经
//! `#[path = "../src/test_support/compose_matrix_fixture.rs"] mod compose_matrix_fixture;`
//! 引入，并 `use compose_matrix_fixture::*;`——[`with_root!`] 展开体内的名字
//! （`Config`/`Path`/`LegacyNode`…）在调用点解析，`macro_rules!` 对非局部名不做定义点
//! 卫生。每个目标独立编译一份本文件，未用面按目标各异，故整文件 allow(dead_code)。
//!
//! 三路径形态照 `benches/infra.rs` 的 `effect_compose_forms`，只换组合机制；叶子、
//! 状态、动作三路径共用：
//!
//! | 路径 | 节点 | 每层委托形态 |
//! |---|---|---|
//! | [`Path::Legacy`] | [`LegacyNode`] | 手写路由；每层 `EffectBuf::new()` 子缓冲 + `pop_front`/`push`；命中才 clone |
//! | [`Path::Compat`] | [`CompatNode`] | `combine` + 子缓冲；命中只凭公开读侧 `route_misses()` 差值；miss = 状态 clone 原样返回后继续链 |
//! | [`Path::Fused`] | [`FusedNode`]（根 [`FusedRoot`]） | `combine_into` 直写根 sink（无中间缓冲、无装箱、无临时 Vec）；根必须是 `Reducer`（分片作根 = E0277） |
//!
//! 为什么 compat/fused 用 `combine`/`combine_into` 函数而非 `combine!` 宏：切片是
//! `children[i]` 不是裸字段，`combine!` 的切片表达式限 `状态类型.字段名`（宏字面限制），
//! 其文档明示这种情形退回函数的 12 参具名形态。
//!
//! 为什么命中只凭 `route_misses()`：`Combine`/`CombineInto` 没有别的公开 hit 信号；
//! 差值判法对「每臂新建实例」与「实例复用」都成立。
//!
//! 为什么叶子 [`LeafFx`] 同时实现 `Reducer` 与 `FragmentInto`：legacy/compat 链的子件
//! 走 `EffectBuf` 出参，fused 链的子件直写 sink；一份叶子让三路径只差组合机制。

#![allow(dead_code)]

use std::cell::Cell;
use std::mem::size_of;
use std::sync::Arc;

use skeleton::{Effect, EffectBuf, EffectId, EffectSink, Fragment, FragmentInto, Reducer};
use skeleton_infra::compose::{Combine, CombineInto, combine, combine_into};

/// 根状态深尺寸上限（含堆上子树）：超配组合在 `initial` 即挡，不进测量。
pub const MAX_DEEP_SIZE: usize = 16 << 20;

/// 矩阵维度（5 维）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// 深度 d ∈ {1, 2, 4}：根到叶子之间的 `Node` 层数。
    pub d: usize,
    /// 宽度 w ∈ {1, 4, 16}：每层子节点数（= 该层链长）。
    pub w: usize,
    /// 叶子每拍产出条数 o ∈ {1, 16, 64, 256, 1024}。
    pub o: usize,
    /// 每层 lift 扇出 f ∈ {0, 1, 3}：0 = 显式丢弃、1 = 透传、3 = 每条进量出 3 条同值。
    pub f: usize,
    /// 每层节点 payload 字节数 s ∈ {8, 4096, 65536}（叶子不带 payload）。
    pub s: usize,
}

impl Config {
    /// 基线配置（单维扫的出发点）。
    pub const BASELINE: Config = Config {
        d: 2,
        w: 4,
        o: 16,
        f: 1,
        s: 8,
    };

    /// 13 个筛选配置：基线 + 单维扫（d∈{1,4}、w∈{1,16}、o∈{1,64,256,1024}、f∈{0,3}、
    /// s∈{4096,65536}）。
    pub const SCREENING: [Config; 13] = [
        Self::BASELINE,
        Config {
            d: 1,
            ..Self::BASELINE
        },
        Config {
            d: 4,
            ..Self::BASELINE
        },
        Config {
            w: 1,
            ..Self::BASELINE
        },
        Config {
            w: 16,
            ..Self::BASELINE
        },
        Config {
            o: 1,
            ..Self::BASELINE
        },
        Config {
            o: 64,
            ..Self::BASELINE
        },
        Config {
            o: 256,
            ..Self::BASELINE
        },
        Config {
            o: 1024,
            ..Self::BASELINE
        },
        Config {
            f: 0,
            ..Self::BASELINE
        },
        Config {
            f: 3,
            ..Self::BASELINE
        },
        Config {
            s: 4096,
            ..Self::BASELINE
        },
        Config {
            s: 65536,
            ..Self::BASELINE
        },
    ];

    /// Hoisted P0 定向复测配置；不扩展默认 screening 矩阵。
    pub const HOISTED_RECHECK: [Config; 1] = [Config {
        d: 1,
        s: 65536,
        ..Self::BASELINE
    }];

    /// 配置名 `d{d}_w{w}_o{o}_f{f}_s{s}`（测试名 / 采集行键）。
    pub fn name(self) -> String {
        format!(
            "d{}_w{}_o{}_f{}_s{}",
            self.d, self.w, self.o, self.f, self.s
        )
    }
}

/// 三路径之一。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Path {
    /// 手写旧形态。
    Legacy,
    /// `combine`（有界兼容：子缓冲 + pop/drain/re-push）。
    Compat,
    /// `combine_into`（融合写入：直写根 sink）。
    Fused,
    /// compat 组合器在 fixture 初始化时预构造并跨拍复用。
    CompatHoisted,
    /// fused 组合器在 fixture 初始化时预构造并跨拍复用。
    FusedHoisted,
}

/// 目标叶子在每层链中的位置。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// 每层下标 0：零 miss。
    First,
    /// 每层下标 w−1：每层 w−1 次 miss。
    Last,
}

impl Target {
    /// 该 target 在宽度 `w` 的每一层里选中的子下标。
    pub fn index(self, w: usize) -> usize {
        match self {
            Self::First => 0,
            Self::Last => w - 1,
        }
    }
}

/// 副作用词表：载荷 = 当拍序号 `n`（效果序列因此逐拍可辨）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Op(pub u64);

/// 全层同型的动作：第 k 层读 `path[k]` 作子下标；`n` 为当拍序号。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Act {
    /// 每层的子下标（深度 ≤ 4）。
    pub path: [u8; 4],
    /// 当拍序号（进 `Op` 载荷）。
    pub n: u64,
}

impl Act {
    /// 指向目标叶子的动作（每层下标取 0 或 w−1）；`n` 置 0，调用方按拍覆写。
    pub fn leaf(cfg: Config, target: Target) -> Self {
        let index = u8::try_from(target.index(cfg.w)).expect("夹具宽度上限 256");
        Self {
            path: [index; 4],
            n: 0,
        }
    }
}

/// 叶子状态（不带 payload）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Leaf {
    /// 已处理动作数。
    pub count: u64,
}

/// 树节点状态：`P` 字节 payload + `w` 个子状态。
pub struct Node<C, const P: usize> {
    pub payload: [u8; P],
    pub children: Vec<C>,
}

thread_local! {
    static CLONES: Cell<u64> = const { Cell::new(0) };
}

impl<C: Clone, const P: usize> Clone for Node<C, P> {
    fn clone(&self) -> Self {
        CLONES.with(|clones| clones.set(clones.get() + 1));
        Self {
            payload: self.payload,
            children: self.children.clone(),
        }
    }
}

/// 本线程累计的 `Node` 克隆次数（线程局部，禁原子：单线程确定性测量）。
pub fn clone_count() -> u64 {
    CLONES.with(Cell::get)
}

/// 清零克隆计数。
pub fn reset_clone_count() {
    CLONES.with(|clones| clones.set(0));
}

/// 夹具状态的共同面：按宽度建空子树、深尺寸、叶子计数（DFS 序）。
pub trait TreeState: Sized {
    /// 宽度 `w` 的空子树（叶子忽略 `w`）。
    fn empty(w: usize) -> Self;
    /// 深尺寸（字节）：自身 + 堆上子树递归。
    fn deep_size(&self) -> usize;
    /// 全部叶子计数，DFS 序。
    fn leaf_counts(&self) -> Vec<u64>;
}

impl TreeState for Leaf {
    fn empty(_: usize) -> Self {
        Self { count: 0 }
    }

    fn deep_size(&self) -> usize {
        size_of::<Self>()
    }

    fn leaf_counts(&self) -> Vec<u64> {
        vec![self.count]
    }
}

impl<C: TreeState, const P: usize> TreeState for Node<C, P> {
    fn empty(w: usize) -> Self {
        Self {
            payload: [0; P],
            children: (0..w).map(|_| C::empty(w)).collect(),
        }
    }

    fn deep_size(&self) -> usize {
        size_of::<Self>() + self.children.iter().map(C::deep_size).sum::<usize>()
    }

    fn leaf_counts(&self) -> Vec<u64> {
        self.children.iter().flat_map(C::leaf_counts).collect()
    }
}

/// 根状态：按宽度建全树 + 深尺寸闸。
fn initial_state<S: TreeState, const P: usize>(w: usize) -> Node<S, P> {
    let state = Node::<S, P>::empty(w);
    assert!(
        state.deep_size() <= MAX_DEEP_SIZE,
        "夹具根状态 deep_size {} 超过 {} 字节（w={w}）",
        state.deep_size(),
        MAX_DEEP_SIZE
    );
    state
}

/// 夹具子件只产 `Run`：拆出 `(id, op)` 供三种 lift 形态逐份重建（`Effect` 既非 Copy
/// 也非 Clone；`Emit` 由组合核心经 wrap 上浮，不进 lift）。
fn run_parts(effect: Effect<Act, Op>) -> (EffectId, Op) {
    match effect {
        Effect::Run { id, op } => (id, op),
        _ => unreachable!("夹具子件只产 Run"),
    }
}

/// 叶子：每拍产 `o` 条 `Run { id: 1..=o, op: Op(a.n) }`，`count += 1`。
#[derive(Clone, Copy)]
pub struct LeafFx {
    o: u64,
}

impl LeafFx {
    /// `o` 条/拍的叶子。
    pub fn new(o: usize) -> Self {
        Self {
            o: u64::try_from(o).expect("夹具 o 不超过 u64::MAX"),
        }
    }

    fn run(&self, n: u64, mut push: impl FnMut(Effect<Act, Op>)) {
        for i in 1..=self.o {
            push(Effect::Run {
                id: EffectId::new(i),
                op: Op(n),
            });
        }
    }
}

impl Reducer for LeafFx {
    type State = Leaf;
    type Action = Act;
    type Op = Op;

    fn initial(&self) -> Leaf {
        Leaf::empty(0)
    }

    fn reduce(&self, s: &Leaf, a: Act, out: &mut EffectBuf<Act, Op>) -> Leaf {
        self.run(a.n, |effect| out.push(effect));
        Leaf { count: s.count + 1 }
    }
}

impl FragmentInto for LeafFx {
    type State = Leaf;
    type Action = Act;
    type Op = Op;

    fn reduce_into<S>(&self, s: &Leaf, a: Act, out: &mut S) -> Leaf
    where
        S: EffectSink<Effect<Act, Op>>,
    {
        self.run(a.n, |effect| out.push(effect));
        Leaf { count: s.count + 1 }
    }
}

/// 节点层构造参数（三路径节点共用）：层号 `k`（本层读 `path[k]`）、宽度 `w`（= 链长）、
/// lift 扇出 `f`、子件。
#[derive(Clone, Copy)]
struct Level<C> {
    k: usize,
    w: usize,
    f: usize,
    child: C,
}

impl<C> Level<C> {
    fn new(cfg: Config, k: usize, child: C) -> Self {
        Self {
            k,
            w: cfg.w,
            f: cfg.f,
            child,
        }
    }
}

/// legacy 臂节点：`Reducer`，手写路由 + 每层一个子缓冲 + pop/push 循环；命中才 clone。
#[derive(Clone, Copy)]
pub struct LegacyNode<C, const P: usize>(Level<C>);

impl<C, const P: usize> LegacyNode<C, P> {
    /// 第 `k` 层节点（`k = 0` 为根）。
    pub fn new(cfg: Config, k: usize, child: C) -> Self {
        Self(Level::new(cfg, k, child))
    }
}

impl<C, const P: usize> Reducer for LegacyNode<C, P>
where
    C: Reducer<Action = Act, Op = Op, State: TreeState>,
{
    type State = Node<C::State, P>;
    type Action = Act;
    type Op = Op;

    fn initial(&self) -> Self::State {
        initial_state::<C::State, P>(self.0.w)
    }

    fn reduce(&self, s: &Self::State, a: Act, out: &mut EffectBuf<Act, Op>) -> Self::State {
        for i in 0..self.0.w {
            if usize::from(a.path[self.0.k]) != i {
                continue;
            }
            let mut child_out: EffectBuf<Act, Op> = EffectBuf::new();
            let child_next = Reducer::reduce(&self.0.child, &s.children[i], a, &mut child_out);
            while let Some(effect) = child_out.pop_front() {
                let (id, op) = run_parts(effect);
                for _ in 0..self.0.f {
                    out.push(Effect::Run { id, op });
                }
            }
            let mut next = s.clone();
            next.children[i] = child_next;
            return next;
        }
        unreachable!(
            "path[{}] = {} 越界（w = {}）：夹具动作须经 Act::leaf 构造",
            self.0.k, a.path[self.0.k], self.0.w
        )
    }
}

/// compat 臂节点：`Reducer`，每层一条 `combine` 链，命中只凭 `route_misses()` 差值。
#[derive(Clone, Copy)]
pub struct CompatNode<C, const P: usize>(Level<C>);

impl<C, const P: usize> CompatNode<C, P> {
    /// 第 `k` 层节点（`k = 0` 为根）。
    pub fn new(cfg: Config, k: usize, child: C) -> Self {
        Self(Level::new(cfg, k, child))
    }
}

impl<C, const P: usize> Reducer for CompatNode<C, P>
where
    C: Reducer<Action = Act, Op = Op, State: TreeState> + Copy + 'static,
{
    type State = Node<C::State, P>;
    type Action = Act;
    type Op = Op;

    fn initial(&self) -> Self::State {
        initial_state::<C::State, P>(self.0.w)
    }

    fn reduce(&self, s: &Self::State, a: Act, out: &mut EffectBuf<Act, Op>) -> Self::State {
        let Level { k, w, f, child } = self.0;
        for i in 0..w {
            let frag = combine(
                move |s: &Self::State| &s.children[i],
                move |s: &mut Self::State, c: C::State| s.children[i] = c,
                std::convert::identity,
                move |a: &Act| (usize::from(a.path[k]) == i).then_some(*a),
                child,
                move |effect: Effect<Act, Op>, out: &mut EffectBuf<Act, Op>| {
                    let (id, op) = run_parts(effect);
                    for _ in 0..f {
                        out.push(Effect::Run { id, op });
                    }
                },
            );
            let misses_before = frag.route_misses();
            let next = frag.reduce(s, a, out);
            if frag.route_misses() == misses_before {
                return next;
            }
            // miss：`next` 是 `s` 的 clone（零效果），丢弃后继续链。
        }
        unreachable!(
            "path[{k}] = {} 越界（w = {w}）：夹具动作须经 Act::leaf 构造",
            a.path[k]
        )
    }
}

/// fused 臂节点：`FragmentInto`，每层一条 `combine_into` 链，效果直写父 sink。
#[derive(Clone, Copy)]
pub struct FusedNode<C, const P: usize>(Level<C>);

impl<C, const P: usize> FusedNode<C, P> {
    /// 第 `k` 层节点。
    pub fn new(cfg: Config, k: usize, child: C) -> Self {
        Self(Level::new(cfg, k, child))
    }
}

impl<C, const P: usize> FragmentInto for FusedNode<C, P>
where
    C: FragmentInto<Action = Act, Op = Op, State: TreeState> + Copy + 'static,
{
    type State = Node<C::State, P>;
    type Action = Act;
    type Op = Op;

    fn reduce_into<S>(&self, s: &Self::State, a: Act, out: &mut S) -> Self::State
    where
        S: EffectSink<Effect<Act, Op>>,
    {
        let Level { k, w, f, child } = self.0;
        for i in 0..w {
            let frag = combine_into(
                move |s: &Self::State| &s.children[i],
                move |s: &mut Self::State, c: C::State| s.children[i] = c,
                std::convert::identity,
                move |a: &Act| (usize::from(a.path[k]) == i).then_some(*a),
                child,
                move |effect: Effect<Act, Op>| {
                    let (id, op) = run_parts(effect);
                    (0..f).map(move |_| Effect::Run { id, op })
                },
            );
            let misses_before = frag.route_misses();
            let next = frag.reduce_into(s, a, out);
            if frag.route_misses() == misses_before {
                return next;
            }
            // miss：`next` 是 `s` 的 clone（零效果），丢弃后继续链。
        }
        unreachable!(
            "path[{k}] = {} 越界（w = {w}）：夹具动作须经 Act::leaf 构造",
            a.path[k]
        )
    }
}

/// fused 臂的根：根契约必须是 `Reducer`（分片作根 = E0277）。`reduce` 把根 `EffectBuf`
/// 当 sink 直通 `FusedNode::reduce_into`——与 bench 的 `combine_into!(..).reduce(s, a, out)`
/// 同一条路径（`CombineInto` 的 `Fragment::reduce` 就是 `reduce_into` + 根缓冲）。
#[derive(Clone, Copy)]
pub struct FusedRoot<C, const P: usize>(Level<C>);

impl<C, const P: usize> FusedRoot<C, P> {
    /// 根（恒为第 0 层）。
    pub fn new(cfg: Config, child: C) -> Self {
        Self(Level::new(cfg, 0, child))
    }
}

impl<C, const P: usize> Reducer for FusedRoot<C, P>
where
    C: FragmentInto<Action = Act, Op = Op, State: TreeState> + Copy + 'static,
{
    type State = Node<C::State, P>;
    type Action = Act;
    type Op = Op;

    fn initial(&self) -> Self::State {
        initial_state::<C::State, P>(self.0.w)
    }

    fn reduce(&self, s: &Self::State, a: Act, out: &mut EffectBuf<Act, Op>) -> Self::State {
        FusedNode::<C, P>(self.0).reduce_into(s, a, out)
    }
}

/// 共享已构造的嵌套分片：只在 fixture 装配时增加一次 Arc，采样热路径不 clone Arc。
pub struct SharedFragment<T>(Arc<T>);

impl<T> SharedFragment<T> {
    pub fn new(fragment: T) -> Self {
        Self(Arc::new(fragment))
    }
}

impl<T> Clone for SharedFragment<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T> Fragment for SharedFragment<T>
where
    T: Fragment,
{
    type State = T::State;
    type Action = T::Action;
    type Op = T::Op;

    fn reduce(
        &self,
        state: &Self::State,
        action: Self::Action,
        out: &mut EffectBuf<Self::Action, Self::Op>,
    ) -> Self::State {
        self.0.reduce(state, action, out)
    }
}

impl<T> FragmentInto for SharedFragment<T>
where
    T: FragmentInto,
{
    type State = T::State;
    type Action = T::Action;
    type Op = T::Op;

    fn reduce_into<S>(
        &self,
        state: &Self::State,
        action: Self::Action,
        out: &mut S,
    ) -> Self::State
    where
        S: EffectSink<Effect<Self::Action, Self::Op>>,
    {
        self.0.reduce_into(state, action, out)
    }
}

/// 只供 benchmark fixture 使用的路由计数面；生产组合器 API 不变。
pub trait RouteMissCounter {
    fn route_misses(&self) -> u64;
}

impl<PS, PA, PO, CS, CA, CO, G, Se, W, U, C, L> RouteMissCounter
    for Combine<PS, PA, PO, CS, CA, CO, G, Se, W, U, C, L>
{
    fn route_misses(&self) -> u64 {
        Combine::route_misses(self)
    }
}

impl<PS, PA, PO, CS, CA, CO, G, Se, W, U, C, L, I> RouteMissCounter
    for CombineInto<PS, PA, PO, CS, CA, CO, G, Se, W, U, C, L, I>
{
    fn route_misses(&self) -> u64 {
        CombineInto::route_misses(self)
    }
}

/// 单个预构造 compat 分片。闭包捕获 sibling/layer/fan-out 参数，
/// 但组合器本身只在 HoistedCompat::new 中创建一次。
fn make_compat_fragment<C, const P: usize>(
    cfg: Config,
    k: usize,
    i: usize,
    child: C,
) -> impl Fragment<State = Node<C::State, P>, Action = Act, Op = Op> + RouteMissCounter
where
    C: Fragment<Action = Act, Op = Op> + Clone + 'static,
    C::State: TreeState,
{
    let f = cfg.f;
    combine(
        move |s: &Node<C::State, P>| &s.children[i],
        move |s: &mut Node<C::State, P>, c: C::State| s.children[i] = c,
        std::convert::identity,
        move |a: &Act| (usize::from(a.path[k]) == i).then_some(*a),
        child.clone(),
        move |effect: Effect<Act, Op>, out: &mut EffectBuf<Act, Op>| {
            let (id, op) = run_parts(effect);
            for _ in 0..f {
                out.push(Effect::Run { id, op });
            }
        },
    )
}

/// Hoisted compat：每个 sibling 的 Combine 在初始化时构造并持有。
pub struct HoistedCompat<F> {
    fragments: Vec<F>,
    w: usize,
    k: usize,
}

impl<F> HoistedCompat<F> {
    pub fn new<C, const P: usize>(
        cfg: Config,
        k: usize,
        child: C,
    ) -> HoistedCompat<
        impl Fragment<State = Node<C::State, P>, Action = Act, Op = Op> + RouteMissCounter,
    >
    where
        C: Fragment<Action = Act, Op = Op> + Clone + 'static,
        C::State: TreeState,
    {
        let fragments = (0..cfg.w)
            .map(|i| make_compat_fragment::<C, P>(cfg, k, i, child.clone()))
            .collect();
        HoistedCompat {
            fragments,
            w: cfg.w,
            k,
        }
    }
}

impl<F> Reducer for HoistedCompat<F>
where
    F: Fragment<Action = Act, Op = Op> + RouteMissCounter,
    F::State: TreeState,
{
    type State = F::State;
    type Action = Act;
    type Op = Op;

    fn initial(&self) -> Self::State {
        let state = F::State::empty(self.w);
        assert!(
            state.deep_size() <= MAX_DEEP_SIZE,
            "hoisted compat 根状态 deep_size {} 超过 {} 字节",
            state.deep_size(),
            MAX_DEEP_SIZE
        );
        state
    }

    fn reduce(
        &self,
        state: &Self::State,
        action: Act,
        out: &mut EffectBuf<Act, Op>,
    ) -> Self::State {
        for fragment in &self.fragments {
            let misses_before = fragment.route_misses();
            let next = fragment.reduce(state, action, out);
            if fragment.route_misses() == misses_before {
                return next;
            }
        }
        unreachable!(
            "hoisted compat path[{}] = {} 越界（w = {}）",
            self.k, action.path[self.k], self.w
        )
    }
}

/// 单个预构造 fused 分片。
fn make_fused_fragment<C, const P: usize>(
    cfg: Config,
    k: usize,
    i: usize,
    child: C,
) -> impl FragmentInto<State = Node<C::State, P>, Action = Act, Op = Op> + RouteMissCounter
where
    C: FragmentInto<Action = Act, Op = Op> + Clone + 'static,
    C::State: TreeState,
{
    let f = cfg.f;
    combine_into(
        move |s: &Node<C::State, P>| &s.children[i],
        move |s: &mut Node<C::State, P>, c: C::State| s.children[i] = c,
        std::convert::identity,
        move |a: &Act| (usize::from(a.path[k]) == i).then_some(*a),
        child.clone(),
        move |effect: Effect<Act, Op>| {
            let (id, op) = run_parts(effect);
            (0..f).map(move |_| Effect::Run { id, op })
        },
    )
}

/// Hoisted fused：每个 sibling 的 CombineInto 在初始化时构造并持有。
pub struct HoistedFused<F> {
    fragments: Vec<F>,
    w: usize,
    k: usize,
}

impl<F> HoistedFused<F> {
    pub fn new<C, const P: usize>(
        cfg: Config,
        k: usize,
        child: C,
    ) -> HoistedFused<
        impl FragmentInto<State = Node<C::State, P>, Action = Act, Op = Op> + RouteMissCounter,
    >
    where
        C: FragmentInto<Action = Act, Op = Op> + Clone + 'static,
        C::State: TreeState,
    {
        let fragments = (0..cfg.w)
            .map(|i| make_fused_fragment::<C, P>(cfg, k, i, child.clone()))
            .collect();
        HoistedFused {
            fragments,
            w: cfg.w,
            k,
        }
    }
}

impl<F> HoistedFused<F>
where
    F: FragmentInto<Action = Act, Op = Op> + RouteMissCounter,
    F::State: TreeState,
{
    fn initial_state(&self) -> F::State {
        let state = F::State::empty(self.w);
        assert!(
            state.deep_size() <= MAX_DEEP_SIZE,
            "hoisted fused 根状态 deep_size {} 超过 {} 字节",
            state.deep_size(),
            MAX_DEEP_SIZE
        );
        state
    }

    fn reduce_to<S>(&self, state: &F::State, action: Act, out: &mut S) -> F::State
    where
        S: EffectSink<Effect<Act, Op>>,
    {
        for fragment in &self.fragments {
            let misses_before = fragment.route_misses();
            let next = FragmentInto::reduce_into(fragment, state, action, out);
            if fragment.route_misses() == misses_before {
                return next;
            }
        }
        unreachable!(
            "hoisted fused path[{}] = {} 越界（w = {}）",
            self.k, action.path[self.k], self.w
        )
    }
}

impl<F> FragmentInto for HoistedFused<F>
where
    F: FragmentInto<Action = Act, Op = Op> + RouteMissCounter,
    F::State: TreeState,
{
    type State = F::State;
    type Action = Act;
    type Op = Op;

    fn reduce_into<S>(&self, state: &Self::State, action: Act, out: &mut S) -> Self::State
    where
        S: EffectSink<Effect<Act, Op>>,
    {
        self.reduce_to(state, action, out)
    }
}

impl<F> Reducer for HoistedFused<F>
where
    F: FragmentInto<Action = Act, Op = Op> + RouteMissCounter,
    F::State: TreeState,
{
    type State = F::State;
    type Action = Act;
    type Op = Op;

    fn initial(&self) -> Self::State {
        self.initial_state()
    }

    fn reduce(
        &self,
        state: &Self::State,
        action: Act,
        out: &mut EffectBuf<Act, Op>,
    ) -> Self::State {
        self.reduce_to(state, action, out)
    }
}

/// 排空效果缓冲：逐条 `pop_front` 收集为 `(id, op)`（保持产出序）。
pub fn drain(out: &mut EffectBuf<Act, Op>) -> Vec<(EffectId, Op)> {
    let mut drained = Vec::new();
    while let Some(effect) = out.pop_front() {
        drained.push(run_parts(effect));
    }
    drained
}

/// 统一入口：按 `(d, s, path)` 单态展开到具体根类型，`body` 以 `root`
/// （`impl Reducer<State = _, Action = Act, Op = Op>`）与 `initial`（`root.initial()`）
/// 展开为块（`return`/`?` 语义不变）。`target` 不参与单态化（只决定 `Act::leaf`
/// 的路径），留在签名里与采集器 `(cfg, path, target)` 的调用口径一致；动作由 body 内
/// `Act::leaf(cfg, target)` 构造。越界的 d/s 在入口 panic（不静默退化成别的配置）。
///
/// 用法：`with_root!(cfg, path, target, |root, initial| { ... })`。
macro_rules! with_root {
    ($cfg:expr, $path:expr, $target:expr, |$root:ident, $initial:ident| $body:block) => {{
        let cfg: Config = $cfg;
        assert!(cfg.w > 0, "with_root!: 宽度须为正（w = {}）", cfg.w);
        match cfg.s {
            8 => with_root_at!(cfg, $path, 8, |$root, $initial| $body),
            4096 => with_root_at!(cfg, $path, 4096, |$root, $initial| $body),
            65536 => with_root_at!(cfg, $path, 65536, |$root, $initial| $body),
            other => panic!("with_root!: s 只支持 8/4096/65536，得 {other}"),
        }
    }};
}
pub(crate) use with_root;

/// [`with_root!`] 的内部件（payload 尺寸已具体）：按 `(d, path)` 展开到根类型。
/// 随 glob 引入即可，不直接调用。
macro_rules! with_root_at {
    ($cfg:expr, $path:expr, $p:literal, |$root:ident, $initial:ident| $body:block) => {{
        match ($cfg.d, $path) {
            (1, Path::Legacy) => {
                let $root = LegacyNode::<_, $p>::new($cfg, 0, LeafFx::new($cfg.o));
                let $initial = ::skeleton::Reducer::initial(&$root);
                $body
            }
            (1, Path::Compat) => {
                let $root = CompatNode::<_, $p>::new($cfg, 0, LeafFx::new($cfg.o));
                let $initial = ::skeleton::Reducer::initial(&$root);
                $body
            }
            (1, Path::Fused) => {
                let $root = FusedRoot::<_, $p>::new($cfg, LeafFx::new($cfg.o));
                let $initial = ::skeleton::Reducer::initial(&$root);
                $body
            }
            (1, Path::CompatHoisted) => {
                let $root = HoistedCompat::new::<_, $p>($cfg, 0, LeafFx::new($cfg.o));
                let $initial = ::skeleton::Reducer::initial(&$root);
                $body
            }
            (1, Path::FusedHoisted) => {
                let $root = HoistedFused::new::<_, $p>($cfg, 0, LeafFx::new($cfg.o));
                let $initial = ::skeleton::Reducer::initial(&$root);
                $body
            }
            (2, Path::Legacy) => {
                let $root = LegacyNode::<_, $p>::new(
                    $cfg,
                    0,
                    LegacyNode::<_, $p>::new($cfg, 1, LeafFx::new($cfg.o)),
                );
                let $initial = ::skeleton::Reducer::initial(&$root);
                $body
            }
            (2, Path::Compat) => {
                let $root = CompatNode::<_, $p>::new(
                    $cfg,
                    0,
                    CompatNode::<_, $p>::new($cfg, 1, LeafFx::new($cfg.o)),
                );
                let $initial = ::skeleton::Reducer::initial(&$root);
                $body
            }
            (2, Path::Fused) => {
                let $root = FusedRoot::<_, $p>::new(
                    $cfg,
                    FusedNode::<_, $p>::new($cfg, 1, LeafFx::new($cfg.o)),
                );
                let $initial = ::skeleton::Reducer::initial(&$root);
                $body
            }
            (2, Path::CompatHoisted) => {
                let $root = HoistedCompat::new::<_, $p>(
                    $cfg,
                    0,
                    SharedFragment::new(HoistedCompat::new::<_, $p>(
                        $cfg,
                        1,
                        LeafFx::new($cfg.o),
                    )),
                );
                let $initial = ::skeleton::Reducer::initial(&$root);
                $body
            }
            (2, Path::FusedHoisted) => {
                let $root = HoistedFused::new::<_, $p>(
                    $cfg,
                    0,
                    SharedFragment::new(HoistedFused::new::<_, $p>(
                        $cfg,
                        1,
                        LeafFx::new($cfg.o),
                    )),
                );
                let $initial = ::skeleton::Reducer::initial(&$root);
                $body
            }
            (4, Path::Legacy) => {
                let $root = LegacyNode::<_, $p>::new(
                    $cfg,
                    0,
                    LegacyNode::<_, $p>::new(
                        $cfg,
                        1,
                        LegacyNode::<_, $p>::new(
                            $cfg,
                            2,
                            LegacyNode::<_, $p>::new($cfg, 3, LeafFx::new($cfg.o)),
                        ),
                    ),
                );
                let $initial = ::skeleton::Reducer::initial(&$root);
                $body
            }
            (4, Path::Compat) => {
                let $root = CompatNode::<_, $p>::new(
                    $cfg,
                    0,
                    CompatNode::<_, $p>::new(
                        $cfg,
                        1,
                        CompatNode::<_, $p>::new(
                            $cfg,
                            2,
                            CompatNode::<_, $p>::new($cfg, 3, LeafFx::new($cfg.o)),
                        ),
                    ),
                );
                let $initial = ::skeleton::Reducer::initial(&$root);
                $body
            }
            (4, Path::Fused) => {
                let $root = FusedRoot::<_, $p>::new(
                    $cfg,
                    FusedNode::<_, $p>::new(
                        $cfg,
                        1,
                        FusedNode::<_, $p>::new(
                            $cfg,
                            2,
                            FusedNode::<_, $p>::new($cfg, 3, LeafFx::new($cfg.o)),
                        ),
                    ),
                );
                let $initial = ::skeleton::Reducer::initial(&$root);
                $body
            }
            (4, Path::CompatHoisted) => {
                let $root = HoistedCompat::new::<_, $p>(
                    $cfg,
                    0,
                    SharedFragment::new(HoistedCompat::new::<_, $p>(
                        $cfg,
                        1,
                        SharedFragment::new(HoistedCompat::new::<_, $p>(
                            $cfg,
                            2,
                            SharedFragment::new(HoistedCompat::new::<_, $p>(
                                $cfg,
                                3,
                                LeafFx::new($cfg.o),
                            )),
                        )),
                    )),
                );
                let $initial = ::skeleton::Reducer::initial(&$root);
                $body
            }
            (4, Path::FusedHoisted) => {
                let $root = HoistedFused::new::<_, $p>(
                    $cfg,
                    0,
                    SharedFragment::new(HoistedFused::new::<_, $p>(
                        $cfg,
                        1,
                        SharedFragment::new(HoistedFused::new::<_, $p>(
                            $cfg,
                            2,
                            SharedFragment::new(HoistedFused::new::<_, $p>(
                                $cfg,
                                3,
                                LeafFx::new($cfg.o),
                            )),
                        )),
                    )),
                );
                let $initial = ::skeleton::Reducer::initial(&$root);
                $body
            }
            (d, _) => panic!("with_root!: d 只支持 1/2/4，得 {d}"),
        }
    }};
}
pub(crate) use with_root_at;
