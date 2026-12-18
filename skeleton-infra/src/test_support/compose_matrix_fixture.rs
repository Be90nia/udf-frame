//! 组合矩阵共享夹具（issue#238 P0「可归因基线」的承重件）：**只测量、不改执行逻辑**。
//!
//! 不编进 lib（`src/test_support/mod.rs` 只声明 `guard`）：由测试/基准目标经
//! `#[path = "../src/test_support/compose_matrix_fixture.rs"] mod compose_matrix_fixture;`
//! 引入，并 `use compose_matrix_fixture::*;`——[`with_root!`] 展开体内的名字
//! （`Config`/`Path`/`LegacyNode`…）在调用点解析，`macro_rules!` 对非局部名不做定义点
//! 卫生。每个目标独立编译一份本文件，未用面按目标各异，故整文件 allow(dead_code,
//! unused_macros, unused_imports)：`with_root_<path>!` 只让调用方展开自己那条路径。
//!
//! 三路径形态照 `benches/infra.rs` 的 `effect_compose_forms`，只换组合机制；叶子、
//! 状态、动作三路径共用：
//!
//! | 路径 | 节点 | 每层委托形态 |
//! |---|---|---|
//! | [`Path::Legacy`] | [`LegacyNode`] | 手写路由；每层 `EffectBuf::new()` 子缓冲 + `pop_front`/`push`；命中才 clone |
//! | [`Path::Compat`] | [`CompatNode`] | `combine` + 子缓冲；命中下标在调用前从动作直选（`unwrap` 恒 `Some`），无 miss 试错 |
//! | [`Path::Fused`] | [`FusedNode`]（根 [`FusedRoot`]） | `combine_into` 直写根 sink（无中间缓冲、无装箱、无临时 Vec）；根必须是 `Reducer`（分片作根 = E0277） |
//! | [`Path::Mut`] | [`MutNode`]（根 [`MutRoot`]） | `combine_mut` 原地改 `&mut` 子切片；整拍只有根一次 snapshot clone（miss 零拷贝），效果直写根 sink |
//!
//! 为什么 compat/fused 用 `combine`/`combine_into` 函数而非 `combine!` 宏：切片是
//! `children[i]` 不是裸字段，`combine!` 的切片表达式限 `状态类型.字段名`（宏字面限制），
//! 其文档明示这种情形退回函数的 12 参具名形态。
//!
//! 为什么命中用「下标直选」而不是 `route_misses()` 差值：差值判法要把未命中的
//! `next`（= `s` 的 clone）丢弃，被条件性丢弃的整份状态只能物化在栈临时、返回时
//! 再拷一份 ⇒ 每拍多一次整状态 memcpy（F4：s=65536 时 fused 假 +45%，差额
//! 0.0203 ns/byte）。动作里已带每层子下标 `a.path[k]`，直选后可让子件返回值处于
//! 尾位置，真实调用方也是无条件接收返回值。`route_misses()` 的产品语义不受影响
//! （它的读侧另有专门测试）。
//!
//! 为什么叶子 [`LeafFx`] 同时实现 `Reducer` 与 `FragmentInto`：legacy/compat 链的子件
//! 走 `EffectBuf` 出参，fused 链的子件直写 sink；一份叶子让三路径只差组合机制。

// 每个目标用的宏/再导出子集不同（未用面按目标各异）⇒ 未用宏与再导出在此允许。
#![allow(dead_code, unused_macros, unused_imports)]

use std::cell::Cell;
use std::mem::size_of;

use skeleton::{
    Effect, EffectBuf, EffectId, EffectSink, EffectWriter, Fragment, FragmentInto, Reducer,
};
use skeleton_infra::compose::{combine, combine_into};
use skeleton_infra::compose_mut::{FragmentMut, combine_mut, transactional_reduce};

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

    /// 全格矩阵（判据#1 全覆盖）：d{1,2,4} × w{1,4,16} × o{1,16,64,256,1024} × f{0,1,3}，
    /// s=8，共 135 格。`with_root_at!` 的臂只按 `(d, path)` 展开，宽度 `w` 是运行时数据
    /// （`Level::new` 取 `cfg.w`）⇒ 9 个 (d,w) 组合全部已被同一批臂覆盖，无需新臂。
    pub const GRID: [Config; 135] = grid_configs();

    /// 64 KiB payload 档（判据#2 字节级）：(d,w) ∈ {1,2,4}×{1,4,16} × o{1,16,1024} ×
    /// f=1，s=65536，共 27 格。其中 d=4,w=16 的 3 格深尺寸 ≈ 286 MiB，超
    /// [`MAX_DEEP_SIZE`]——采集器按 [`Config::fits`] 跳过（`initial` 的闸是硬界）。
    pub const GRID_S65536: [Config; 27] = grid_s65536_configs();

    /// 配置名 `d{d}_w{w}_o{o}_f{f}_s{s}`（测试名 / 采集行键）。
    pub fn name(self) -> String {
        format!(
            "d{}_w{}_o{}_f{}_s{}",
            self.d, self.w, self.o, self.f, self.s
        )
    }

    /// 深尺寸闭式（与 `TreeState::deep_size` 同口径）：Σ_{L<d} w^L·(s + `Vec` 头) +
    /// w^d·`size_of::<Leaf>()`。s ∈ {8,4096,65536} 均为 `Vec` 对齐倍数 ⇒ 无填充。
    pub fn deep_size_estimate(self) -> usize {
        let node = self.s + size_of::<Vec<Leaf>>();
        let mut total = 0;
        let mut width = 1;
        for _ in 0..self.d {
            total += width * node;
            width *= self.w;
        }
        total + width * size_of::<Leaf>()
    }

    /// 是否在夹具的深尺寸硬界内（超配组合不进测量）。
    pub fn fits(self) -> bool {
        self.deep_size_estimate() <= MAX_DEEP_SIZE
    }
}

/// [`Config::GRID`] 的构造（135 = 3×3×5×3 笛卡尔积，s=8）。
const fn grid_configs() -> [Config; 135] {
    let (ds, ws, os, fs) = ([1, 2, 4], [1, 4, 16], [1, 16, 64, 256, 1024], [0, 1, 3]);
    let mut out = [Config::BASELINE; 135];
    let (mut i, mut di) = (0, 0);
    while di < ds.len() {
        let mut wi = 0;
        while wi < ws.len() {
            let mut oi = 0;
            while oi < os.len() {
                let mut fi = 0;
                while fi < fs.len() {
                    out[i] = Config {
                        d: ds[di],
                        w: ws[wi],
                        o: os[oi],
                        f: fs[fi],
                        s: 8,
                    };
                    i += 1;
                    fi += 1;
                }
                oi += 1;
            }
            wi += 1;
        }
        di += 1;
    }
    out
}

/// [`Config::GRID_S65536`] 的构造（27 = 3×3×3，f=1，s=65536）。
const fn grid_s65536_configs() -> [Config; 27] {
    let (ds, ws, os) = ([1, 2, 4], [1, 4, 16], [1, 16, 1024]);
    let mut out = [Config::BASELINE; 27];
    let (mut i, mut di) = (0, 0);
    while di < ds.len() {
        let mut wi = 0;
        while wi < ws.len() {
            let mut oi = 0;
            while oi < os.len() {
                out[i] = Config {
                    d: ds[di],
                    w: ws[wi],
                    o: os[oi],
                    f: 1,
                    s: 65536,
                };
                i += 1;
                oi += 1;
            }
            wi += 1;
        }
        di += 1;
    }
    out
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
    /// `combine_mut`（原地 reduce：根快照一次 + 向下 `&mut` 更新，融合写入）。
    Mut,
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

/// `f` 份 `Run` 的具名迭代器（替代 `(0..f).map(closure)`）：`Effect` 既非 `Copy` 也非
/// `Clone`，逐份重建只能靠闭包，而闭包类型会作为 `CombineMut` 的 `I` 类型参数把整条
/// mut 泛型链再嵌一遍 ⇒ mangled 名每层翻倍。具名类型的名字只引用自身，不随链深增长
/// （macOS 的 Apple ld 对符号名长度有断言）。
pub struct RunRepeats {
    left: usize,
    id: EffectId,
    op: Op,
}

impl RunRepeats {
    /// `times` 份 `Run { id, op }`。
    pub fn new(times: usize, id: EffectId, op: Op) -> Self {
        Self {
            left: times,
            id,
            op,
        }
    }
}

impl Iterator for RunRepeats {
    type Item = Effect<Act, Op>;

    fn next(&mut self) -> Option<Self::Item> {
        self.left = self.left.checked_sub(1)?;
        Some(Effect::Run {
            id: self.id,
            op: self.op,
        })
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

    fn reduce(&self, s: &Leaf, a: Act, out: &mut EffectWriter<Act, Op>) -> Leaf {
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

    fn reduce(&self, s: &Self::State, a: Act, out: &mut EffectWriter<Act, Op>) -> Self::State {
        for i in 0..self.0.w {
            if usize::from(a.path[self.0.k]) != i {
                continue;
            }
            let mut child_out: EffectBuf<Act, Op> = EffectBuf::new();
            let child_next = Reducer::reduce(
                &self.0.child,
                &s.children[i],
                a,
                &mut EffectWriter::from(&mut child_out),
            );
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

/// compat 臂节点：`Reducer`，每层一条 `combine` 链；命中下标在调用前从动作直选，
/// 子件返回值处于尾位置（无条件返回），无 miss 试错克隆。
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

    fn reduce(&self, s: &Self::State, a: Act, out: &mut EffectWriter<Act, Op>) -> Self::State {
        let Level { k, w, f, child } = self.0;
        let i = usize::from(a.path[k]);
        assert!(
            i < w,
            "path[{k}] = {i} 越界（w = {w}）：夹具动作须经 Act::leaf 构造"
        );
        let frag = combine(
            move |s: &Self::State| &s.children[i],
            move |s: &mut Self::State, c: C::State| s.children[i] = c,
            std::convert::identity,
            |a: &Act| Some(*a),
            child,
            move |effect: Effect<Act, Op>, out: &mut EffectWriter<Act, Op>| {
                let (id, op) = run_parts(effect);
                for _ in 0..f {
                    out.push(Effect::Run { id, op });
                }
            },
        );
        // 命中即一层 `combine` 借出额度（强世界租约协议；#279 案乙后协议锚在
        // 适配器树世界根缓冲上，触发次数口径不变：每命中层一次）。
        #[cfg(feature = "testing")]
        staging::note_reserve();
        // 案乙挂载：缓冲 combine 是强世界分片，经框架根适配器进窄视图世界；
        // 最终转交由根 cap 兜底。
        skeleton_infra::compose::TreeRoot::new(frag).reduce(s, a, out)
    }
}

/// fused 臂节点：`FragmentInto`，每层一条 `combine_into` 链，效果直写父 sink；
/// 命中下标在调用前从动作直选，子件返回值处于尾位置（无条件返回），无 miss 试错。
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
        let i = usize::from(a.path[k]);
        assert!(
            i < w,
            "path[{k}] = {i} 越界（w = {w}）：夹具动作须经 Act::leaf 构造"
        );
        let frag = combine_into(
            move |s: &Self::State| &s.children[i],
            move |s: &mut Self::State, c: C::State| s.children[i] = c,
            std::convert::identity,
            |a: &Act| Some(*a),
            child,
            move |effect: Effect<Act, Op>| {
                let (id, op) = run_parts(effect);
                (0..f).map(move |_| Effect::Run { id, op })
            },
        );
        // 尾位置：子件返回值直接作本层返回值，无「不命中就丢弃」分支。
        frag.reduce_into(s, a, out)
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

    fn reduce(&self, s: &Self::State, a: Act, out: &mut EffectWriter<Act, Op>) -> Self::State {
        FusedNode::<C, P>(self.0).reduce_into(s, a, out)
    }
}

/// 原地臂节点：`FragmentMut`，每层一条 `combine_mut` 链，效果直写父 sink；
/// 状态经 `&mut` 原地更新（miss 零拷贝，不是「clone 原样返回」）。
#[derive(Clone, Copy)]
pub struct MutNode<C, const P: usize>(Level<C>);

impl<C, const P: usize> MutNode<C, P> {
    /// 第 `k` 层节点（`k = 0` 为根）。
    pub fn new(cfg: Config, k: usize, child: C) -> Self {
        Self(Level::new(cfg, k, child))
    }
}

impl<C, const P: usize> FragmentMut for MutNode<C, P>
where
    C: FragmentMut<Action = Act, Op = Op, State: TreeState> + Copy + 'static,
{
    type State = Node<C::State, P>;
    type Action = Act;
    type Op = Op;

    fn reduce_mut<S>(&self, s: &mut Self::State, a: Act, out: &mut S)
    where
        S: EffectSink<Effect<Act, Op>>,
    {
        let Level { k, w, f, child } = self.0;
        for i in 0..w {
            let frag = combine_mut(
                move |s: &mut Self::State| &mut s.children[i],
                std::convert::identity,
                move |a: &Act| (usize::from(a.path[k]) == i).then_some(*a),
                child,
                move |effect: Effect<Act, Op>| {
                    let (id, op) = run_parts(effect);
                    // 具名迭代器（而非 `(0..f).map(closure)`）：见 `RunRepeats` 的注释。
                    RunRepeats::new(f, id, op)
                },
            );
            let misses_before = frag.route_misses();
            frag.reduce_mut(s, a, out);
            if frag.route_misses() == misses_before {
                return;
            }
            // miss：工作副本没动，继续链（旧路径此处要 clone 整份子树再丢弃）。
        }
        unreachable!(
            "path[{k}] = {} 越界（w = {w}）：夹具动作须经 Act::leaf 构造",
            a.path[k]
        )
    }
}

/// 原地臂的根：根契约必须是 `Reducer`；`reduce` 走 `transactional_reduce`
/// （**每拍一次**根快照 + 原地 reduce + 提交副本）。
#[derive(Clone, Copy)]
pub struct MutRoot<C, const P: usize>(Level<C>);

impl<C, const P: usize> MutRoot<C, P> {
    /// 根（恒为第 0 层）。
    pub fn new(cfg: Config, child: C) -> Self {
        Self(Level::new(cfg, 0, child))
    }
}

impl<C, const P: usize> Reducer for MutRoot<C, P>
where
    // 根快照要 `Clone`（只有根需要；`FragmentMut::State` 本身不要 `Clone`）。
    C: FragmentMut<Action = Act, Op = Op, State: TreeState> + Copy + 'static,
    C::State: Clone,
{
    type State = Node<C::State, P>;
    type Action = Act;
    type Op = Op;

    fn initial(&self) -> Self::State {
        initial_state::<C::State, P>(self.0.w)
    }

    fn reduce(&self, s: &Self::State, a: Act, out: &mut EffectWriter<Act, Op>) -> Self::State {
        transactional_reduce(&MutNode::<C, P>(self.0), s, a, out)
    }
}

/// 排空效果缓冲：逐条 `pop_front` 收集为 `(id, op)`（保持产出序）。
/// 框架侧 helper：直接持有真实 [`EffectBuf`]（#279 权威面），不借 writer。
pub fn drain(out: &mut EffectBuf<Act, Op>) -> Vec<(EffectId, Op)> {
    let mut drained = Vec::new();
    while let Some(effect) = out.pop_front() {
        drained.push(run_parts(effect));
    }
    drained
}

/// 统一入口（运行时分派）：按 `(d, s)` 展开**四条** path 的根类型。只有要遍历多条路径
/// 的调用方（采集器 example、bench）用它；测试若要缩小单态化体量（macOS 的 Apple ld
/// 对符号名长度有断言），改用下面的 `with_root_<path>!` 只展开自己那条。
///
/// 用法：`with_root!(cfg, path, target, |root, initial| { ... })`。`target` 不参与单态化
/// （只决定 `Act::leaf` 的路径），留在签名里与采集器的调用口径一致。
macro_rules! with_root {
    ($cfg:expr, $path:expr, $target:expr, |$root:ident, $initial:ident| $body:block) => {{
        let cfg: Config = $cfg;
        match $path {
            Path::Legacy => with_root_legacy!(cfg, |$root, $initial| $body),
            Path::Compat => with_root_compat!(cfg, |$root, $initial| $body),
            Path::Fused => with_root_fused!(cfg, |$root, $initial| $body),
            Path::Mut => with_root_mut!(cfg, |$root, $initial| $body),
        }
    }};
}
pub(crate) use with_root;

/// 单 path 入口：只展开 `Path::Legacy` 的臂——其余路径的单态化在本调用点不存在。
/// `$cfg` 须是 `Config` 的 place 表达式（体内按 `$cfg.d` / `$cfg.o` 多次读取）；
/// `w > 0` 与 `d`/`s` 的界与 [`with_root!`] 一致。
macro_rules! with_root_legacy {
    ($cfg:expr, |$root:ident, $initial:ident| $body:block) => {
        with_root_by_size!(with_root_at_legacy, $cfg, |$root, $initial| $body)
    };
}
pub(crate) use with_root_legacy;

/// 单 path 入口：只展开 `Path::Compat` 的臂——其余路径的单态化在本调用点不存在。
/// `$cfg` 须是 `Config` 的 place 表达式（体内按 `$cfg.d` / `$cfg.o` 多次读取）；
/// `w > 0` 与 `d`/`s` 的界与 [`with_root!`] 一致。
macro_rules! with_root_compat {
    ($cfg:expr, |$root:ident, $initial:ident| $body:block) => {
        with_root_by_size!(with_root_at_compat, $cfg, |$root, $initial| $body)
    };
}
pub(crate) use with_root_compat;

/// 单 path 入口：只展开 `Path::Fused` 的臂——其余路径的单态化在本调用点不存在。
/// `$cfg` 须是 `Config` 的 place 表达式（体内按 `$cfg.d` / `$cfg.o` 多次读取）；
/// `w > 0` 与 `d`/`s` 的界与 [`with_root!`] 一致。
macro_rules! with_root_fused {
    ($cfg:expr, |$root:ident, $initial:ident| $body:block) => {
        with_root_by_size!(with_root_at_fused, $cfg, |$root, $initial| $body)
    };
}
pub(crate) use with_root_fused;

/// 单 path 入口：只展开 `Path::Mut` 的臂——其余路径的单态化在本调用点不存在。
/// `$cfg` 须是 `Config` 的 place 表达式（体内按 `$cfg.d` / `$cfg.o` 多次读取）；
/// `w > 0` 与 `d`/`s` 的界与 [`with_root!`] 一致。
macro_rules! with_root_mut {
    ($cfg:expr, |$root:ident, $initial:ident| $body:block) => {
        with_root_by_size!(with_root_at_mut, $cfg, |$root, $initial| $body)
    };
}
pub(crate) use with_root_mut;

/// [`with_root!`] 族的 `s` 分发件（payload 尺寸在类型里，必须是字面量）。
macro_rules! with_root_by_size {
    ($at:ident, $cfg:expr, |$root:ident, $initial:ident| $body:block) => {{
        let cfg: Config = $cfg;
        assert!(cfg.w > 0, "with_root!: 宽度须为正（w = {}）", cfg.w);
        match cfg.s {
            8 => $at!(cfg, 8, |$root, $initial| $body),
            4096 => $at!(cfg, 4096, |$root, $initial| $body),
            65536 => $at!(cfg, 65536, |$root, $initial| $body),
            other => panic!("with_root!: s 只支持 8/4096/65536，得 {other}"),
        }
    }};
}
pub(crate) use with_root_by_size;

/// `Path::Legacy` 的 `(d, payload)` 臂（`d` 只 1/2/4；越界在入口 panic）。
macro_rules! with_root_at_legacy {
    ($cfg:expr, $p:literal, |$root:ident, $initial:ident| $body:block) => {{
        match $cfg.d {
            1 => {
                let $root = LegacyNode::<_, $p>::new($cfg, 0, LeafFx::new($cfg.o));
                let $initial = ::skeleton::Reducer::initial(&$root);
                $body
            }
            2 => {
                let $root = LegacyNode::<_, $p>::new(
                    $cfg,
                    0,
                    LegacyNode::<_, $p>::new($cfg, 1, LeafFx::new($cfg.o)),
                );
                let $initial = ::skeleton::Reducer::initial(&$root);
                $body
            }
            4 => {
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
            d => panic!("with_root!: d 只支持 1/2/4，得 {d}"),
        }
    }};
}
pub(crate) use with_root_at_legacy;

/// `Path::Compat` 的 `(d, payload)` 臂（`d` 只 1/2/4；越界在入口 panic）。
macro_rules! with_root_at_compat {
    ($cfg:expr, $p:literal, |$root:ident, $initial:ident| $body:block) => {{
        match $cfg.d {
            1 => {
                let $root = CompatNode::<_, $p>::new($cfg, 0, LeafFx::new($cfg.o));
                let $initial = ::skeleton::Reducer::initial(&$root);
                $body
            }
            2 => {
                let $root = CompatNode::<_, $p>::new(
                    $cfg,
                    0,
                    CompatNode::<_, $p>::new($cfg, 1, LeafFx::new($cfg.o)),
                );
                let $initial = ::skeleton::Reducer::initial(&$root);
                $body
            }
            4 => {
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
            d => panic!("with_root!: d 只支持 1/2/4，得 {d}"),
        }
    }};
}
pub(crate) use with_root_at_compat;

/// `Path::Fused` 的 `(d, payload)` 臂（`d` 只 1/2/4；越界在入口 panic）。
macro_rules! with_root_at_fused {
    ($cfg:expr, $p:literal, |$root:ident, $initial:ident| $body:block) => {{
        match $cfg.d {
            1 => {
                let $root = FusedRoot::<_, $p>::new($cfg, LeafFx::new($cfg.o));
                let $initial = ::skeleton::Reducer::initial(&$root);
                $body
            }
            2 => {
                let $root = FusedRoot::<_, $p>::new(
                    $cfg,
                    FusedNode::<_, $p>::new($cfg, 1, LeafFx::new($cfg.o)),
                );
                let $initial = ::skeleton::Reducer::initial(&$root);
                $body
            }
            4 => {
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
            d => panic!("with_root!: d 只支持 1/2/4，得 {d}"),
        }
    }};
}
pub(crate) use with_root_at_fused;

/// `Path::Mut` 的 `(d, payload)` 臂（`d` 只 1/2/4；越界在入口 panic）。
macro_rules! with_root_at_mut {
    ($cfg:expr, $p:literal, |$root:ident, $initial:ident| $body:block) => {{
        match $cfg.d {
            1 => {
                let $root = MutRoot::<_, $p>::new(
                    $cfg,
                    ::skeleton_infra::compose::TreeRoot::new(
                        ::skeleton_infra::compose_mut::BufferedMut::new(LeafFx::new($cfg.o)),
                    ),
                );
                let $initial = ::skeleton::Reducer::initial(&$root);
                $body
            }
            2 => {
                let $root = MutRoot::<_, $p>::new(
                    $cfg,
                    MutNode::<_, $p>::new(
                        $cfg,
                        1,
                        ::skeleton_infra::compose::TreeRoot::new(
                            ::skeleton_infra::compose_mut::BufferedMut::new(LeafFx::new($cfg.o)),
                        ),
                    ),
                );
                let $initial = ::skeleton::Reducer::initial(&$root);
                $body
            }
            4 => {
                let $root = MutRoot::<_, $p>::new(
                    $cfg,
                    MutNode::<_, $p>::new(
                        $cfg,
                        1,
                        MutNode::<_, $p>::new(
                            $cfg,
                            2,
                            MutNode::<_, $p>::new(
                                $cfg,
                                3,
                                ::skeleton_infra::compose::TreeRoot::new(
                                    ::skeleton_infra::compose_mut::BufferedMut::new(LeafFx::new(
                                        $cfg.o,
                                    )),
                                ),
                            ),
                        ),
                    ),
                );
                let $initial = ::skeleton::Reducer::initial(&$root);
                $body
            }
            d => panic!("with_root!: d 只支持 1/2/4，得 {d}"),
        }
    }};
}
pub(crate) use with_root_at_mut;

// ── staging 三计数器（判据#2：条数级高水位 / reserve 触发次数 / 字节数）────────────
//
// 口径（都是实测，不是按配置推算）：
// ① `peak_live`：根出参缓冲里同时在途的效果条数峰值。夹具一拍只在末尾排空 ⇒ 拍末
//    `EffectBuf::len()` 即高水位；闭式 = `o·f^d`（f=0 时为 0：子件效果在该层被丢弃，
//    没进根缓冲）。它与路径无关，故也是「三路径语义相同」的又一条不变量。
// ② `reserve_events`：staging 额度借出（`EffectBuf::reserve_all_remaining`）的触发
//    次数。只有走 `combine` 的兼容臂每命中一层借一次（`compose.rs` 的 `Fragment::reduce`
//    → 子缓冲 + 逐条归还 credit）；手写路由的 legacy 与 `combine_into` 直写 sink 的
//    fused 都不借额度 ⇒ 0。这是本夹具唯一能**实测**到协议触发的路径差异。
// ③ `bytes`：`peak_live · size_of::<Effect<Act, Op>>()` = 暂存效果的载荷字节（不含
//    `VecDeque` 余量）。真实分配器字节另见采集器 `alloc` 阶段（`CountingAllocator`）。
//
// 门控 `testing`：计数器是本夹具自己的 TLS 账，纯计时构建（`--features compose`）里
// 连记账语句都不编（`note_*` 调用点全在 `#[cfg(feature = "testing")]` 下）⇒ 零计时污染。
#[cfg(feature = "testing")]
pub mod staging {
    use super::*;
    use std::cell::Cell;

    thread_local! {
        static LEDGER: Cell<Ledger> = const { Cell::new(Ledger::new()) };
    }

    #[derive(Clone, Copy)]
    struct Ledger {
        peak_live: usize,
        reserve_events: usize,
        tracking: bool,
    }

    impl Ledger {
        const fn new() -> Self {
            Self {
                peak_live: 0,
                reserve_events: 0,
                tracking: true,
            }
        }
    }

    /// 一拍的 staging 观测。
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct Staging {
        /// 根缓冲在途条数峰值（= `o·f^d`）。
        pub peak_live: usize,
        /// staging 额度借出触发次数（仅 `combine` 路径非零）。
        pub reserve_events: usize,
        /// 暂存效果载荷字节（`peak_live · size_of::<Effect>`）。
        pub bytes: usize,
    }

    /// 开关跟踪（变异自证用）：关掉后 [`staging_profile`] 三项全零，跑的动作不变。
    pub fn set_tracking(on: bool) {
        LEDGER.with(|ledger| {
            let mut value = ledger.get();
            value.tracking = on;
            ledger.set(value);
        });
    }

    /// 兼容臂每命中一层调用一次（= 一次 `reserve_all_remaining` 借出）。
    pub(crate) fn note_reserve() {
        LEDGER.with(|ledger| {
            let mut value = ledger.get();
            if value.tracking {
                value.reserve_events += 1;
                ledger.set(value);
            }
        });
    }

    fn note_live(live: usize) {
        LEDGER.with(|ledger| {
            let mut value = ledger.get();
            if value.tracking && live > value.peak_live {
                value.peak_live = live;
                ledger.set(value);
            }
        });
    }

    fn reset() {
        LEDGER.with(|ledger| {
            let tracking = ledger.get().tracking;
            ledger.set(Ledger {
                peak_live: 0,
                reserve_events: 0,
                tracking,
            });
        });
    }

    fn take() -> Staging {
        LEDGER.with(|ledger| {
            let value = ledger.get();
            // 复位计数但保留跟踪开关（同一次 with 内完成，避免对同一 key 递归 with）。
            ledger.set(Ledger {
                peak_live: 0,
                reserve_events: 0,
                tracking: value.tracking,
            });
            Staging {
                peak_live: value.peak_live,
                reserve_events: value.reserve_events,
                bytes: value.peak_live * size_of::<Effect<Act, Op>>(),
            }
        })
    }

    /// 一拍后在途效果条数（不走账本 ⇒ 可与并行测试共存）。运行时分派版给采集器 example
    /// 用（它按路径遍历）；测试改用 `staged_items_<path>`——未用路径不产生单态化
    /// （macOS 的 Apple ld 对符号名长度有断言）。
    pub fn staged_items(cfg: Config, path: Path, target: Target) -> usize {
        match path {
            Path::Legacy => staged_items_legacy(cfg, target),
            Path::Compat => staged_items_compat(cfg, target),
            Path::Fused => staged_items_fused(cfg, target),
            Path::Mut => staged_items_mut(cfg, target),
        }
    }

    /// 跑一拍并取三计数器（拍首清零 → reduce → 拍末取账；建树动作不在账内）。运行时分派版。
    pub fn staging_profile(cfg: Config, path: Path, target: Target) -> Staging {
        match path {
            Path::Legacy => staging_profile_legacy(cfg, target),
            Path::Compat => staging_profile_compat(cfg, target),
            Path::Fused => staging_profile_fused(cfg, target),
            Path::Mut => staging_profile_mut(cfg, target),
        }
    }

    fn staged_items_body<R>(cfg: Config, target: Target, root: &R, initial: R::State) -> usize
    where
        R: Reducer<Action = Act, Op = Op>,
    {
        let mut out: EffectBuf<Act, Op> = EffectBuf::new();
        let _next = Reducer::reduce(
            root,
            &initial,
            Act::leaf(cfg, target),
            &mut EffectWriter::from(&mut out),
        );
        out.len()
    }

    fn staging_profile_body<R>(cfg: Config, target: Target, root: &R, initial: R::State)
    where
        R: Reducer<Action = Act, Op = Op>,
    {
        let mut out: EffectBuf<Act, Op> = EffectBuf::new();
        let _next = Reducer::reduce(
            root,
            &initial,
            Act::leaf(cfg, target),
            &mut EffectWriter::from(&mut out),
        );
        note_live(out.len());
    }

    /// 单 path 版（测试用）：只展开该 path 的根类型。
    macro_rules! staging_per_path {
        ($(($items:ident, $profile:ident, $with_root:ident)),* $(,)?) => {$(
            pub fn $items(cfg: Config, target: Target) -> usize {
                $with_root!(cfg, |root, initial| {
                    staged_items_body(cfg, target, &root, initial)
                })
            }

            pub fn $profile(cfg: Config, target: Target) -> Staging {
                reset();
                $with_root!(cfg, |root, initial| {
                    staging_profile_body(cfg, target, &root, initial)
                });
                take()
            }
        )*};
    }

    staging_per_path! {
        (staged_items_legacy, staging_profile_legacy, with_root_legacy),
        (staged_items_compat, staging_profile_compat, with_root_compat),
        (staged_items_fused, staging_profile_fused, with_root_fused),
        (staged_items_mut, staging_profile_mut, with_root_mut),
    }
}

// `cargo bench` 构建带 `cfg(test)` 但剥离 `#[test]` 项（无 harness）⇒ 本模块的导入
// 在 bench/example 构建里显示「未用」；测试本身在 `cargo test` 下照常使用这些导入。
#[cfg(all(test, feature = "testing"))]
#[allow(unused_imports)]
mod staging_tests {
    use super::staging::{
        Staging, set_tracking, staged_items_compat, staged_items_fused, staged_items_legacy,
        staging_profile_compat, staging_profile_fused, staging_profile_legacy,
    };
    use super::*;
    use std::collections::BTreeSet;

    const PATHS: [Path; 3] = [Path::Legacy, Path::Compat, Path::Fused];

    /// 三路径取样口（`PATHS` 不含 Mut）：逐 path 调单态版，未用路径不展开。
    fn staged_items(cfg: Config, path: Path, target: Target) -> usize {
        match path {
            Path::Legacy => staged_items_legacy(cfg, target),
            Path::Compat => staged_items_compat(cfg, target),
            Path::Fused => staged_items_fused(cfg, target),
            Path::Mut => unreachable!("`PATHS` 只有三路径"),
        }
    }

    fn staging_profile(cfg: Config, path: Path, target: Target) -> Staging {
        match path {
            Path::Legacy => staging_profile_legacy(cfg, target),
            Path::Compat => staging_profile_compat(cfg, target),
            Path::Fused => staging_profile_fused(cfg, target),
            Path::Mut => unreachable!("`PATHS` 只有三路径"),
        }
    }

    /// 全格覆盖：135 格名唯一、9 个 (d,w) 组合齐全，且每格三路径的在途条数都等于
    /// 闭式 `o·f^d`（宏臂对 (d,w) 全覆盖的证据：没有 w 维度上的分支）。
    #[test]
    fn grid_covers_all_135_cells() {
        let names: BTreeSet<String> = Config::GRID.iter().map(|cfg| cfg.name()).collect();
        assert_eq!(names.len(), 135, "GRID 有重复或缺失配置");
        let combos: BTreeSet<(usize, usize)> =
            Config::GRID.iter().map(|cfg| (cfg.d, cfg.w)).collect();
        assert_eq!(combos.len(), 9, "9 个 (d,w) 组合必须齐全，实得 {combos:?}");
        assert!(
            Config::GRID.iter().all(|cfg| cfg.fits()),
            "s=8 档全部应在 16 MiB 闸内"
        );
        for cfg in Config::GRID {
            let expected = cfg.o * cfg.f.pow(cfg.d as u32);
            for path in PATHS {
                assert_eq!(
                    staged_items(cfg, path, Target::First),
                    expected,
                    "{} {path:?}: 根缓冲在途条数 ≠ o·f^d",
                    cfg.name()
                );
            }
        }

        assert_eq!(Config::GRID_S65536.len(), 27);
        assert!(
            Config::GRID_S65536
                .iter()
                .all(|cfg| cfg.s == 65536 && cfg.f == 1)
        );
        let oversize: Vec<String> = Config::GRID_S65536
            .iter()
            .filter(|cfg| !cfg.fits())
            .map(|cfg| cfg.name())
            .collect();
        assert_eq!(
            oversize,
            [
                "d4_w16_o1_f1_s65536",
                "d4_w16_o16_f1_s65536",
                "d4_w16_o1024_f1_s65536"
            ],
            "超 16 MiB 闸的只有 (d4,w16) 三格（采集器按 fits 跳过）"
        );
    }

    /// 计数器会动 + 变异自证：三路径的在途条数/字节都等于闭式，reserve 只在兼容臂
    /// 非零（= 每层借一次额度）；关掉跟踪后三项归零，闭式断言必然不成立。
    #[test]
    fn counters_move_and_tracking_off_kills_them() {
        let cfg = Config {
            d: 2,
            w: 4,
            o: 4,
            f: 3,
            s: 8,
        };
        let expected = cfg.o * cfg.f.pow(cfg.d as u32);
        for path in PATHS {
            let live = staging_profile(cfg, path, Target::First);
            assert_eq!(live.peak_live, expected, "{path:?}: 在途条数峰值 ≠ o·f^d");
            assert_eq!(
                live.bytes,
                expected * size_of::<Effect<Act, Op>>(),
                "{path:?}: 载荷字节 ≠ 条数×单项尺寸"
            );
            let leases = if path == Path::Compat { cfg.d } else { 0 };
            assert_eq!(
                live.reserve_events, leases,
                "{path:?}: reserve 触发次数（只有 combine 每层借一次额度）"
            );
        }

        set_tracking(false);
        let off = staging_profile(cfg, Path::Compat, Target::First);
        set_tracking(true);
        assert_eq!(off, Staging::default(), "关掉跟踪后三项必须全零");
        assert_ne!(
            off.peak_live, expected,
            "关掉跟踪后读数仍等于闭式 ⇒ 闭式断言没有鉴别力"
        );
    }
}
