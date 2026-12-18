//! 组合域：父子分片组合器（协作 = 显式结构，字符串路由组合的封死形态）。
//!
//! 契约层的组合概念只有一句——「Feature 以显式委托组合：父 reduce 内调子
//! reduce + 镜头闭包」（[`skeleton::Reducer`] 的自然用法）；本域是把六参样板收口的
//! 便利件：[`combine`] 函数（12 泛型参具名形态）+ [`combine()`] 宏（从切片
//! 表达式生成六闭包，见下）。

use std::marker::PhantomData;
use std::sync::atomic::{AtomicU64, Ordering};

use skeleton::{
    BridgedInto, BridgedMut, Effect, EffectBuf, EffectSink, EffectWriter, Fragment, FragmentInto,
    Infallible, SinkLease, StagingEffectSink,
};

use crate::compose_mut::FragmentMut;

// 组合命名空间面（issue#163）：`combine!` 的 `namespaces:` 臂在**编译期**断言这里的
// 校验函数；宏在采用方 crate 展开，故路径必须经 `$crate::compose::` 公开可达。
pub use skeleton::{EffectNamespace, validate_effect_namespaces};

/// 组合器：父子分片，协作=显式结构（字符串路由组合的封死形态）。
///
/// - `get`/`set`：父状态内子切片的读写镜头
/// - `wrap`/`unwrap`：子 action 上浮 / 父 action 下沉路由；`unwrap` 返回
///   `None` = 本层不路由，状态克隆原样返回、零效果（父层分支自理）。
///   miss 不再纯静默：每次计入 [`Combine::route_misses`]（读侧留痕，语义不变）。
///   子效果里的 `Emit(CA)` 由核心经 `wrap` 自动上浮为 `Emit(PA)`——`lift_fx`
///   只会收到 `Run`/`Cancel` 两形（词表上提与 action 上浮分工，参数零死位）
/// - `lift_fx`：子效果词表到父词表的显式上提（同形出参：写父 `out`）。
///   参数**零省略**：确有子效果而写 `|_, _| {}` 即「显式丢弃」；零效果子件
///   （`Op = Infallible`，可证明无 `Run`/`Cancel` 可丢）走 `combine!` 省略
///   `lift` 的形态——那条路径的子件经 [`assert_effect_free`] 在编译期钉死为
///   `Infallible`
///
/// # Examples
///
/// 父子分片最小例（零效果词表，`lift_fx` 无可上提即空转）：子切片承载计数，
/// 子 action 经 `wrap`/`unwrap` 上浮/下沉路由；根状态由父 Feature 的
/// `initial` 显式构造（含子初值），路由分支整条委托分片（完整含效果词表形态见
/// `tests/combine_teststore.rs`）：
///
/// ```
/// use skeleton::{BridgedInto, EffectWriter, Fragment, Infallible, NoFx, Reducer, Store as _};
/// use skeleton_infra::compose::{combine, TreeRoot};
/// use skeleton_infra::runtime::SyncStore;
///
/// #[derive(Clone, Debug, PartialEq)]
/// struct Parent { total: u32, child: u32 }
///
/// #[derive(Clone, Debug, PartialEq)]
/// enum PAction { Child(CAction), Touch }
///
/// #[derive(Clone, Debug, PartialEq)]
/// enum CAction { Add(u32) }
///
/// struct ChildCounter;
///
/// impl Reducer for ChildCounter {
///     type State = u32;
///     type Action = CAction;
///     type Op = Infallible;
///     fn initial(&self) -> u32 { 0 }
///     fn reduce(&self, s: &u32, a: CAction, _out: &mut EffectWriter<CAction, Infallible>) -> u32 {
///         match a { CAction::Add(n) => s + n }
///     }
/// }
///
/// /// 子切片分片：get/set 镜头 + wrap/unwrap 路由 + lift_fx 效果上提（12 参具名）
/// fn counter_fragment()
/// -> impl BridgedInto<State = Parent, Action = PAction, Op = Infallible> {
///     combine(
///         |p: &Parent| &p.child,                 // get：子切片读镜头
///         |p: &mut Parent, c: u32| p.child = c,  // set：子切片写回
///         PAction::Child,                        // wrap：子 action 上浮
///         |p: &PAction| match p {                // unwrap：父 action 下沉路由
///             PAction::Child(c) => Some(c.clone()),
///             PAction::Touch => None,
///         },
///         ChildCounter,                          // child：子 reducer
///         |_, _| {},                             // lift_fx：子零效果，无可上提
///     )
/// }
///
/// struct ParentFeature;
///
/// impl Reducer for ParentFeature {
///     type State = Parent;
///     type Action = PAction;
///     type Op = Infallible;
///     fn initial(&self) -> Parent { Parent { total: 100, child: 0 } }
///     fn reduce(&self, s: &Parent, a: PAction, out: &mut EffectWriter<PAction, Infallible>) -> Parent {
///         match a {
///             // 路由命中的子 action：整条委托分片（案乙：经框架根适配器挂载）
///             PAction::Child(_) => TreeRoot::new(counter_fragment()).reduce(s, a, out),
///             PAction::Touch => Parent { total: s.total + 1, child: s.child },
///         }
///     }
/// }
///
/// let store = SyncStore::new(ParentFeature, NoFx);
/// store.dispatch(PAction::Child(CAction::Add(2))); // wrap 下沉 → 子切片迁移
/// store.dispatch(PAction::Child(CAction::Add(3))); // → 5
/// store.dispatch(PAction::Touch);                  // 父自有分支，子切片不动
/// assert_eq!(*store.snapshot(), Parent { total: 101, child: 5 });
/// store.close();
/// ```
///
/// 产物实现 [`Fragment`] 不实现 [`skeleton::Reducer`]：分片作根 = **E0277 编译期拒绝**
/// （错误信息经 `#[diagnostic::on_unimplemented]` 自带修复指引）。根状态由父
/// Feature 的 `initial` 显式构造（含子切片初值），分片只承载 reduce 委托
/// （禁静默空状态：不以 `PS: Default` 界逼「非法状态进类型」的 State 写退化初值）。
///
/// 分片作根在类型层拒绝（E0277；doctest 即外部 crate 视角编译验证）：
///
/// ```compile_fail
/// use skeleton::{EffectBuf, Infallible, NoFx, Reducer};
/// use skeleton_infra::runtime::SyncStore;
///
/// #[derive(Clone, Debug, PartialEq)]
/// struct Parent { total: u32, child: u32 }
///
/// #[derive(Clone, Debug, PartialEq)]
/// enum PAction { Child(u32) }
///
/// struct ChildCounter;
///
/// impl Reducer for ChildCounter {
///     type State = u32;
///     type Action = u32;
///     type Op = Infallible;
///     fn initial(&self) -> u32 { 0 }
///     fn reduce(&self, s: &u32, a: u32, _o: &mut EffectWriter<u32>) -> u32 { s + a }
/// }
///
/// let fragment = skeleton_infra::combine!(ChildCounter, Parent.child, PAction::Child);
/// let _store = SyncStore::new(fragment, NoFx); // E0277：Combine 只实现 Fragment（分片），不实现 Reducer（根契约）
/// ```
pub fn combine<PS, PA, PO, CS, CA, CO, G, Se, W, U, C, L>(
    get: G,
    set: Se,
    wrap: W,
    unwrap: U,
    child: C,
    lift_fx: L,
) -> Combine<PS, PA, PO, CS, CA, CO, G, Se, W, U, C, L>
where
    PS: Clone + Send,
    PA: Send,
    G: Fn(&PS) -> &CS + 'static,
    Se: Fn(&mut PS, CS) + 'static,
    W: Fn(CA) -> PA + 'static,
    U: Fn(&PA) -> Option<CA> + 'static,
    C: Fragment<State = CS, Action = CA, Op = CO>,
    L: Fn(Effect<CA, CO>, &mut EffectWriter<PA, PO>) + 'static,
{
    Combine {
        get,
        set,
        wrap,
        unwrap,
        child,
        lift_fx,
        route_miss: AtomicU64::new(0),
        branch_cap: None,
        _slices: PhantomData,
    }
}

/// 装配期闸（零开销恒等）：子件效果词表必须**可证明为空**
/// （`C: Fragment<Op = Infallible>`）。
///
/// [`combine`] 的 `lift_fx` 零省略——顺手写 `|_, _| {}` 只是「显式丢弃」。本
/// 函数把「子词表确实无效果」写成类型界：子件 `Op` 一旦从 `Infallible` 换成
/// 任何可构造的词表（含 `()`），**装配点即 E0271**，组合不会静默退化成「子
/// `Run`/`Cancel` 被丢掉而状态迁移照常成功」——「子件加了个效果词表，父组合
/// 悄悄停止转发」这类装配漂移被挡在编译期（issue#124/#199）。
///
/// `combine!` 省略 `lift` 的两种形态都经本函数包住子件；要丢弃非空子词表的
/// 效果必须写 `discard_effects`（宏）或 `|_, _| {}`（[`combine`] 函数）。恒等
/// 返回 + 纯泛型实例化：零 dyn、零装箱、零运行时分支。
pub fn assert_effect_free<C>(child: C) -> C
where
    C: Fragment<Op = Infallible>,
{
    child
}

/// 组合宏：从切片表达式生成六闭包，收口 [`combine`] 的 12 泛型参手写。
///
/// **unchecked/legacy 标注（#279 P0-B，方案 B）**：不写 `namespaces:` 臂 = 不校验 =
/// 旧兼容面。可发 `Run`/`Cancel` 的独立子件接同一 store 时，**checked 入口
/// `combine_checked!` 强制声明 disjoint namespace**——遗漏声明在 unchecked 面
/// 不报错（#163 已知边界），checked 入口把它变成编译期缺臂错误。
///
/// 两形态：
///
/// - **变体短形态**：`枚举::变体` 一体生成 wrap/unwrap（unwrap 自 `&PA` 克隆
///   上浮，要求子 action `Clone`）。
/// - **显式形态**：`wrap:`/`unwrap:`/`lift:` 逐项显式给——非 Clone 词表与
///   复杂路由的逃生口，语义与 [`combine`] 函数逐参对应。
///
/// 效果词表三档，缺省档是**安全档**（issue#124/#199）：
///
/// | 写法 | 何时可用 | 语义 |
/// |---|---|---|
/// | 省略 `lift` | 子件 `Op = Infallible`（其余词表装配点编译错） | 零效果上提（可证明无 `Run`/`Cancel` 可丢） |
/// | `lift: <闭包>` | 任意词表 | 逐条显式上提 |
/// | `discard_effects` | 任意词表 | **显式丢弃**子 `Run`/`Cancel`：数据丢失决定写在调用点 |
///
/// 省略 `lift` 时子件先过 [`assert_effect_free`]（`C: Fragment<Op = Infallible>`
/// 类型界）：子件日后换成非空效果词表，父组合在装配点编译失败，不会静默变成
/// 丢效果的组合。两种形态的非空词表漏写效果各有一份编译期拒绝：
///
/// 短形态省略 `lift` + 非空子词表 = 编译错（`ChildOp` 可构造 ⇒ 无零效果证明）：
///
/// ```compile_fail
/// use skeleton::{EffectBuf, Fragment};
///
/// struct Parent { child: u32 }
/// enum PAction { Child(u32) }
/// enum ChildOp { Notify }
/// struct ChildFx;
///
/// impl Fragment for ChildFx {
///     type State = u32;
///     type Action = u32;
///     type Op = ChildOp;
///     fn reduce(&self, s: &u32, a: u32, _out: &mut EffectWriter<u32, ChildOp>) -> u32 { s + a }
/// }
///
/// fn fragment() -> impl Fragment<State = Parent, Action = PAction, Op = ChildOp> {
///     skeleton_infra::combine!(ChildFx, Parent.child, PAction::Child) // E0271/E0277
/// }
/// ```
///
/// 显式形态省略 `lift` + 非空子词表 = 同一个闸（不是另一条宽松路径）：
///
/// ```compile_fail
/// use skeleton::{EffectBuf, Fragment};
///
/// struct Parent { child: u32 }
/// enum PAction { Child(u32) }
/// enum ChildOp { Notify }
/// struct ChildFx;
///
/// impl Fragment for ChildFx {
///     type State = u32;
///     type Action = u32;
///     type Op = ChildOp;
///     fn reduce(&self, s: &u32, a: u32, _out: &mut EffectWriter<u32, ChildOp>) -> u32 { s + a }
/// }
///
/// fn fragment() -> impl Fragment<State = Parent, Action = PAction, Op = ChildOp> {
///     skeleton_infra::combine!(
///         ChildFx,
///         Parent.child,
///         wrap: PAction::Child,
///         unwrap: |a: &PAction| match a { PAction::Child(c) => Some(*c) },
///     ) // E0271/E0277
/// }
/// ```
///
/// 切片表达式限 `状态类型.字段名` 裸段（宏字面限制：泛型/路径状态退回
/// [`combine`] 显式形态）。产物 `Op` 由采用方返回类型注解钉住（与
/// [`combine`] 同）；子切片类型与子 reducer 的 `State` 不匹配 = 装配点编译错。
///
/// # Examples
///
/// 变体短形态，组合面一行（完整分片语义与显式形态见 [`combine`] 的
/// 父子分片例与 `tests/combine_teststore.rs`）：
///
/// ```
/// use skeleton::{BridgedInto, EffectWriter, Fragment, Infallible, NoFx, Reducer, Store as _};
/// use skeleton_infra::compose::TreeRoot;
/// use skeleton_infra::runtime::SyncStore;
///
/// #[derive(Clone, Debug, PartialEq)]
/// struct Parent { total: u32, child: u32 }
///
/// #[derive(Clone, Debug, PartialEq)]
/// enum PAction { Child(u32), Touch }
///
/// struct ChildCounter;
///
/// impl Reducer for ChildCounter {
///     type State = u32;
///     type Action = u32;
///     type Op = Infallible;
///     fn initial(&self) -> u32 { 0 }
///     fn reduce(&self, s: &u32, a: u32, _out: &mut EffectWriter<u32, Infallible>) -> u32 {
///         s + a
///     }
/// }
///
/// fn counter_fragment()
/// -> impl BridgedInto<State = Parent, Action = PAction, Op = Infallible> {
///     skeleton_infra::combine!(ChildCounter, Parent.child, PAction::Child)
/// }
///
/// struct ParentFeature;
///
/// impl Reducer for ParentFeature {
///     type State = Parent;
///     type Action = PAction;
///     type Op = Infallible;
///     fn initial(&self) -> Parent { Parent { total: 100, child: 0 } }
///     fn reduce(&self, s: &Parent, a: PAction, out: &mut EffectWriter<PAction, Infallible>) -> Parent {
///         match a {
///             PAction::Child(_) => TreeRoot::new(counter_fragment()).reduce(s, a, out),
///             PAction::Touch => Parent { total: s.total + 1, child: s.child },
///         }
///     }
/// }
///
/// let store = SyncStore::new(ParentFeature, NoFx);
/// store.dispatch(PAction::Child(2)); // unwrap 路由 → 子迁移 → set 写回切片
/// store.dispatch(PAction::Touch);    // 未路由：本层自理，子切片不动
/// assert_eq!(*store.snapshot(), Parent { total: 101, child: 2 });
/// store.close();
/// ```
///
/// # 组合命名空间声明（issue#163）
///
/// 独立子件**不自动可组合**：`combine!` 原值转发子件的 `Run { id }` / `Cancel { id }`，
/// 两个各自从 1 计数的子件装上同一 store 就会撞 id（见 [`skeleton::EffectId`] 的
/// 「组合纪律」段）。组合方用 `namespaces: [("子件名", lo, hi), …]` 显式声明各子件占用
/// 的 id 区间（**含两端**；`Run`/`Cancel` 共用同一 id 空间 ⇒ 每个子件只声明一次），宏在
/// **编译期**断言区间互不相交且不倒置——重叠 = 编译错误，不是运行期 panic。
/// **不写 `namespaces:` = 不校验 = 保持现状**（旧写法一字不动）。
///
/// 只看显式形态（`wrap`/`unwrap`/`lift` 全写）：声明是装配方关切，装配方本来就在写
/// 显式形态；短变体的三条捷径臂不提供 `namespaces:`。
///
/// ```
/// use skeleton::{BridgedInto, EffectWriter, Infallible, Reducer};
///
/// #[derive(Clone, Debug, PartialEq)]
/// struct Parent { timer: u32, http: u32 }
///
/// #[derive(Clone, Debug, PartialEq)]
/// enum PAction { Timer(u32), Http(u32) }
///
/// struct Counter;
///
/// impl Reducer for Counter {
///     type State = u32;
///     type Action = u32;
///     type Op = Infallible;
///     fn initial(&self) -> u32 { 0 }
///     fn reduce(&self, s: &u32, a: u32, _out: &mut EffectWriter<u32, Infallible>) -> u32 { s + a }
/// }
///
/// fn timer_fragment() -> impl BridgedInto<State = Parent, Action = PAction, Op = Infallible> {
///     skeleton_infra::combine!(
///         Counter,
///         Parent.timer,
///         wrap: PAction::Timer,
///         unwrap: |p: &PAction| match p { PAction::Timer(c) => Some(*c), _ => None },
///         lift: |_, _| {},
///         // 本装配点全部子件自报区间（timer 0..=999，http 1000..=1999）
///         namespaces: [("timer", 0, 999), ("http", 1000, 1999)],
///     )
/// }
/// # let _ = timer_fragment;
/// ```
///
/// 重叠在编译期即被拒（与运行期同一个判定函数，`const` 断言）：
///
/// ```compile_fail
/// # use skeleton::{EffectBuf, Fragment, Infallible, Reducer};
/// # #[derive(Clone, Debug, PartialEq)] struct Parent { timer: u32 }
/// # #[derive(Clone, Debug, PartialEq)] enum PAction { Timer(u32) }
/// # struct Counter;
/// # impl Reducer for Counter {
/// #     type State = u32;
/// #     type Action = u32;
/// #     type Op = Infallible;
/// #     fn initial(&self) -> u32 { 0 }
/// #     fn reduce(&self, s: &u32, a: u32, _o: &mut EffectWriter<u32, Infallible>) -> u32 { s + a }
/// # }
/// # fn f() -> impl Fragment<State = Parent, Action = PAction, Op = Infallible> {
/// skeleton_infra::combine!(
///     Counter,
///     Parent.timer,
///     wrap: PAction::Timer,
///     unwrap: |p: &PAction| match p { PAction::Timer(c) => Some(*c), _ => None },
///     lift: |_, _| {},
///     namespaces: [("timer", 0, 999), ("http", 500, 1499)], // ERROR: 与 timer 相交
/// )
/// # }
/// ```
#[macro_export]
macro_rules! combine {
    // 变体短形态（省略 lift = 安全形态）：wrap/unwrap 由变体构造子一体生成
    // （unwrap 克隆上浮），效果面经 assert_effect_free 的 Op=Infallible 闸
    ($child:expr, $state:ident . $field:ident, $pa:ident :: $variant:ident $(,)?) => {
        $crate::combine!(
            $child,
            $state . $field,
            wrap: $pa :: $variant,
            unwrap: |p: &$pa| match p {
                $pa :: $variant(c) => Some(c.clone()),
                _ => None,
            },
        )
    };
    // 变体短形态 + 显式 lift
    ($child:expr, $state:ident . $field:ident, $pa:ident :: $variant:ident,
        lift: $lift:expr $(,)?) => {
        $crate::combine!(
            $child,
            $state . $field,
            wrap: $pa :: $variant,
            unwrap: |p: &$pa| match p {
                $pa :: $variant(c) => Some(c.clone()),
                _ => None,
            },
            lift: $lift,
        )
    };
    // 变体短形态 + 显式丢弃（子效果不转发：数据丢失决定在调用点显形）
    ($child:expr, $state:ident . $field:ident, $pa:ident :: $variant:ident,
        discard_effects $(,)?) => {
        $crate::combine!(
            $child,
            $state . $field,
            wrap: $pa :: $variant,
            unwrap: |p: &$pa| match p {
                $pa :: $variant(c) => Some(c.clone()),
                _ => None,
            },
            discard_effects,
        )
    };
    // 显式形态（省略 lift = 安全形态）：子件经零效果闸，lift 固定空转
    ($child:expr, $state:ident . $field:ident,
        wrap: $wrap:expr, unwrap: $unwrap:expr $(,)?) => {
        $crate::compose::combine(
            |p: &$state| &p.$field,           // get：子切片读镜头
            |p: &mut $state, c| p.$field = c, // set：子切片写回（c 类型由赋值位钉死）
            $wrap,
            $unwrap,
            $crate::compose::assert_effect_free($child),
            |_, _| {},
        )
    };
    // 显式形态 + 显式丢弃
    ($child:expr, $state:ident . $field:ident,
        wrap: $wrap:expr, unwrap: $unwrap:expr, discard_effects $(,)?) => {
        $crate::compose::combine(
            |p: &$state| &p.$field,
            |p: &mut $state, c| p.$field = c,
            $wrap,
            $unwrap,
            $child,
            |_, _| {},
        )
    };
    // 显式形态 + lift + 显式命名空间声明（issue#163）：各子件自报效果 ID 区间，
    // 装配期**编译期**校验（重叠/倒置 = 编译错误）。不写 namespaces: 走下面那臂
    // ⇒ 未声明路径的展开一字不变（不声明 = 不校验 = 现状）。
    ($child:expr, $state:ident . $field:ident,
        wrap: $wrap:expr, unwrap: $unwrap:expr, lift: $lift:expr,
        namespaces: [$(($ns_name:literal, $ns_lo:expr, $ns_hi:expr)),* $(,)?] $(,)?) => {{
        const _: () = assert!(
            matches!(
                $crate::compose::validate_effect_namespaces(&[
                    $($crate::compose::EffectNamespace::new($ns_name, $ns_lo, $ns_hi)),*
                ]),
                Ok(())
            ),
            "combine!: 子件声明的效果 ID 命名空间重叠或区间倒置 —— 独立子件不自动可组合；让各 namespaces: 区间互不相交（Run/Cancel 共用同一 id 空间），或去掉 namespaces: 放弃校验（见 skeleton::EffectId 文档「组合纪律」）"
        );
        $crate::combine!(
            $child,
            $state . $field,
            wrap: $wrap,
            unwrap: $unwrap,
            lift: $lift,
        )
    }};
    // 显式形态 + lift：与 combine 函数逐参对应
    ($child:expr, $state:ident . $field:ident,
        wrap: $wrap:expr, unwrap: $unwrap:expr, lift: $lift:expr $(,)?) => {
        $crate::compose::combine(
            |p: &$state| &p.$field,
            |p: &mut $state, c| p.$field = c,
            $wrap,
            $unwrap,
            $child,
            $lift,
        )
    };
}

/// **checked 组合入口（#279 P0-B，方案 B）**：`namespaces:` 强制——每个可能产
/// `Run`/`Cancel` 的独立子件必须声明 disjoint id 区间（含两端），宏在编译期
/// 断言互不相交且不倒置（与 `combine!` 的 `namespaces:` 臂同一 validator）。
/// 不带 `namespaces:` 的装配**无匹配臂 = 编译错**（unchecked 缺声明的静默面在
/// 此封死）；unchecked/legacy 路径保留为 `combine!`。
///
/// ```
/// use skeleton::{EffectBuf, EffectWriter, Infallible, Reducer};
///
/// struct Counter;
/// impl Reducer for Counter {
///     type State = u32;
///     type Action = u32;
///     type Op = Infallible;
///     fn initial(&self) -> u32 { 0 }
///     fn reduce(&self, s: &u32, a: u32, _out: &mut EffectWriter<u32, Infallible>) -> u32 { s + a }
/// }
///
/// # #[derive(Clone, Debug, PartialEq)] struct Parent { timer: u32, http: u32 }
/// # #[derive(Clone, Debug, PartialEq)] enum PAction { Timer(u32), Http(u32) }
/// let frag = skeleton_infra::combine_checked!(
///     Counter,
///     Parent.timer,
///     wrap: PAction::Timer,
///     unwrap: |p: &PAction| match p { PAction::Timer(c) => Some(*c), _ => None },
///     lift: |_, _: &mut EffectWriter<PAction, Infallible>| {},
///     // checked：区间声明必填（timer 0..=999，http 1000..=1999 互不相交）
///     namespaces: [("timer", 0, 999), ("http", 1000, 1999)],
/// );
/// # let _ = frag;
/// ```
///
/// 漏写 `namespaces:`（checked 缺声明）= 无匹配臂编译错：
///
/// ```compile_fail
/// # use skeleton::{EffectWriter, Infallible, Reducer};
/// # struct Counter;
/// # impl Reducer for Counter {
/// #     type State = u32; type Action = u32; type Op = Infallible;
/// #     fn initial(&self) -> u32 { 0 }
/// #     fn reduce(&self, s: &u32, a: u32, _o: &mut EffectWriter<u32, Infallible>) -> u32 { s + a }
/// # }
/// # #[derive(Clone)] struct Parent { timer: u32 }
/// # #[derive(Clone)] enum PAction { Timer(u32) }
/// # fn f() {
/// skeleton_infra::combine_checked!(
///     Counter,
///     Parent.timer,
///     wrap: PAction::Timer,
///     unwrap: |p: &PAction| match p { PAction::Timer(c) => Some(*c), _ => None },
///     lift: |_, _| {},
///     // ERROR: checked 入口缺 namespaces 声明（无匹配臂）
/// )
/// # }
/// ```
#[macro_export]
macro_rules! combine_checked {
    // 变体短形态 + namespaces（checked 必填）
    ($child:expr, $state:ident . $field:ident, $pa:ident :: $variant:ident,
        namespaces: [$(($ns_name:literal, $ns_lo:expr, $ns_hi:expr)),* $(,)?] $(,)?) => {{
        const _: () = assert!(
            matches!(
                $crate::compose::validate_effect_namespaces(&[
                    $($crate::compose::EffectNamespace::new($ns_name, $ns_lo, $ns_hi)),*
                ]),
                Ok(())
            ),
            "combine_checked!: 子件声明的效果 ID 命名空间重叠或区间倒置 —— 独立子件不自动可组合；让各 namespaces: 区间互不相交"
        );
        $crate::combine!(
            $child,
            $state . $field,
            wrap: $pa :: $variant,
            unwrap: |p: &$pa| match p {
                $pa :: $variant(c) => Some(c.clone()),
                _ => None,
            },
            lift: |_, _| {},
            namespaces: [$(($ns_name, $ns_lo, $ns_hi)),*],
        )
    }};
    // 显式形态 + namespaces（checked 必填）
    ($child:expr, $state:ident . $field:ident,
        wrap: $wrap:expr, unwrap: $unwrap:expr, lift: $lift:expr,
        namespaces: [$(($ns_name:literal, $ns_lo:expr, $ns_hi:expr)),* $(,)?] $(,)?) => {{
        const _: () = assert!(
            matches!(
                $crate::compose::validate_effect_namespaces(&[
                    $($crate::compose::EffectNamespace::new($ns_name, $ns_lo, $ns_hi)),*
                ]),
                Ok(())
            ),
            "combine_checked!: 子件声明的效果 ID 命名空间重叠或区间倒置 —— 独立子件不自动可组合"
        );
        $crate::combine!(
            $child,
            $state . $field,
            wrap: $wrap,
            unwrap: $unwrap,
            lift: $lift,
            namespaces: [$(($ns_name, $ns_lo, $ns_hi)),*],
        )
    }};
}

/// [`combine`] 产物（具名类型，字段私有、只经 [`combine`] 构造）：镜头/路由
/// 闭包 + 子 reducer + 效果上提闭包，零 dyn 零装箱；六个状态/词表参数与六个
/// 闭包参数经泛型记名——采用方可用 `Combine<_, _, …>` 注解或别名持有产物，
/// 匿名 `impl Fragment` 形态做不到。
///
/// 性能锚（2026-10-16 批 C 定性，release/std Instant 粗测，详见
/// 批 C 性能锚（本地留存，未入库））：组合税个位数 ns——combine! 装配 vs
/// 等义手装单 Feature 的 dispatch 全含差值五轮交错中位 ~0-2ns（带 ±5ns）；
/// 裸 reduce 两臂同折叠至 ~1ns 不可分辨（闭包全 ZST 逐字内联、子
/// `EffectBuf` 空态零分配）——「零 dyn 零装箱」零额外分配实证。
///
/// # 并发边界（G01/Store 契约对齐，#327 §6）
///
/// 组合器是同步委托机制，不拥有并发 dispatch 调度；`route_miss` 用 `AtomicU64`
/// 只为读侧可见，**不**因此承诺任意 `Combine` 实例可跨线程共享——闭包/子件的
/// `Send`/`Sync` auto-trait 由具体泛型成员决定。作为根 `Reducer` 装配进
/// `SyncStore` 时须满足其 `Send + Sync` 根界；捕非 `Send` 数据（如 `Rc`）的
/// 闭包让根 Reducer 失去该界，装配点编译拒绝（不提供不真实的多线程承诺）：
///
/// ```compile_fail
/// use std::rc::Rc;
/// use skeleton::{Effect, EffectBuf, Fragment, Infallible, NoFx, Reducer};
/// use skeleton_infra::runtime::SyncStore;
///
/// #[derive(Clone, Debug, PartialEq)]
/// struct Parent { child: u32 }
///
/// #[derive(Clone, Debug, PartialEq)]
/// enum PAction { Child(u32) }
///
/// struct ChildCounter;
///
/// impl Reducer for ChildCounter {
///     type State = u32;
///     type Action = u32;
///     type Op = Infallible;
///     fn initial(&self) -> u32 { 0 }
///     fn reduce(&self, s: &u32, a: u32, _o: &mut EffectWriter<u32, Infallible>) -> u32 { s + a }
/// }
///
/// /// 根 Reducer 持有产物：unwrap 闭包捕 `Rc` ⇒ 产物非 `Send`。
/// struct ParentFeature<F> {
///     frag: F,
/// }
///
/// impl<F> Reducer for ParentFeature<F>
/// where
///     F: Fragment<State = Parent, Action = PAction, Op = Infallible>,
/// {
///     type State = Parent;
///     type Action = PAction;
///     type Op = Infallible;
///     fn initial(&self) -> Parent { Parent { child: 0 } }
///     fn reduce(&self, s: &Parent, a: PAction, out: &mut EffectWriter<PAction, Infallible>) -> Parent {
///         self.frag.reduce(s, a, out)
///     }
/// }
///
/// let probe = Rc::new(());
/// let frag = skeleton_infra::combine!(
///     ChildCounter,
///     Parent.child,
///     wrap: PAction::Child,
///     unwrap: move |p: &PAction| {
///         let _hold = &probe; // 非 Send 值进闭包
///         match p { PAction::Child(c) => Some(*c), _ => None }
///     },
///     lift: |_, _| {},
/// );
/// let _store = SyncStore::new(ParentFeature { frag }, NoFx); // E0277：根界不满足
/// ```
pub struct Combine<PS, PA, PO, CS, CA, CO, G, Se, W, U, C, L> {
    get: G,
    set: Se,
    wrap: W,
    unwrap: U,
    child: C,
    lift_fx: L,
    /// 路由 miss 计数（读侧 [`Combine::route_misses`]）：`unwrap` 返 `None`
    /// 即 +1——miss 语义不变（状态克隆原样返回、零效果），只从「吞了没人
    /// 知道」变「吞了几次看得见」。miss 路径专属，命中路径零开销。
    route_miss: AtomicU64,
    /// 宽度预算（issue#250）：`None` = 不限（现状，子缓冲全额借出父剩余额度）；
    /// `Some(cap)` = 子缓冲只借出 min(剩余, cap)，见 [`Combine::with_branch_budget`]。
    branch_cap: Option<usize>,
    _slices: PhantomData<(PS, PA, PO, CS, CA, CO)>,
}

impl<PS, PA, PO, CS, CA, CO, G, Se, W, U, C, L> Combine<PS, PA, PO, CS, CA, CO, G, Se, W, U, C, L> {
    /// 路由 miss 读侧：本实例收到 action 后 `unwrap` 返回 `None` 的**累计尝试
    /// 次数**（`Relaxed` 单调诊断计数）。读数是「未命中尝试数」，**不是确认的
    /// 路由 bug 数**（#327 统一释义）：父层把同一 action 探测式送进 N 个子分片
    /// 是正常路由流程，非目标分支的正常未命中同样计入——每拍至多 N−1 次正常
    /// miss，非零或增长只作诊断信号，判读必须对照本装配的路由模型与预期 miss
    /// 基线。计数口径：
    /// - 只累计本实例 `unwrap=None` 调用；父层根本没把 action 送进本分片的
    ///   action 不产生计数（「父层自理」走父分支不会到达分片）；
    /// - 计数随实例：宏产物按调用重建则计数随新实例清零，需要跨 dispatch
    ///   累计就把分片装配一次持有（闭包全 ZST，持有零成本）；
    /// - `Relaxed` 读数是与状态/效果迁移**不构成同一原子快照**的诊断值；
    /// - 命中路径零原子操作（miss 路径专属一次 `fetch_add`）。
    pub fn route_misses(&self) -> u64 {
        self.route_miss.load(Ordering::Relaxed)
    }

    /// 宽度预算（issue#250，消费本产物）：限制**本层子分支**的子缓冲在父级转交
    /// 决策前最多暂存 `cap` 条——子缓冲只从父缓冲借出 min(剩余, cap)（不再全额
    /// 借出），单分支吃不满整段暂存预算（D-250-1：全额借出 ⇒ 宽度相关峰值，
    /// 实测 w=64 广播下旧路径峰值 ≈ 2× 融合路径）。
    ///
    /// 溢出语义 = **拒绝（全有或全无）**：子缓冲到界即置溢出标志，沿父链传回根，
    /// store 整次拒绝（不静默截断、不停放——停放归 runtime 回灌深度预算；
    /// 条数界≠字节界，字节面归 caller-owned）。嵌套组合：每层独立设 cap，
    /// 未设层沿用「全额借出」现状。不调用本方法 = 现状，命中路径零改动。
    pub fn with_branch_budget(mut self, cap: usize) -> Self {
        self.branch_cap = Some(cap);
        self
    }
}

/// 组合树框架根适配器（案乙，G02/#279 D-1）：缓冲组合树挂进**窄视图世界**
/// （reducer/Fragment 的 [`EffectWriter`] 出参）的唯一入口。
///
/// #279 翻转后 [`Fragment::reduce`] 只借出只写视图，租借协议（[`SinkLease`]）
/// 需要受控 sink——它们只能在持有真实 [`EffectBuf`] 的框架层运行。本适配器在
/// 自己的 reduce 里开一棵**树世界根缓冲**（真实 EffectBuf），树内各层预算协议
/// （[`Combine::with_branch_budget`] 等）原样锚在其上；reduce 返回后整段转交
/// 窄视图，最终额度由 store 的根缓冲 cap 兜底。
///
/// **分支预算溢出显形（语义注记，#250「explicit fail」档）**：窄视图无任何把
/// 溢出 latch 传回 store 根缓冲的通道（compile-fail 固定件钉死：writer 上无
/// `mark_overflowed`/`overflowed`），树世界 latch 置位时本适配器在边界
/// **fail-visible panic**——效果整段丢弃、状态不发布（走 store 的 reducer
/// panic 路径收口：零转发、账目归零、store 不报废）。用户 Feature 直接转发
/// 缓冲组合产物 = E0277 编译期拒绝（`Combine` 不再实现 [`Fragment`]）。
#[derive(Clone, Copy)]
pub struct TreeRoot<F> {
    inner: F,
}

impl<F> TreeRoot<F> {
    /// 包一层组合树（`Combine` 产物 / [`Buffered`](skeleton::Buffered) 适配器等强世界件）。
    pub fn new(inner: F) -> Self {
        Self { inner }
    }

    /// 取回被包装的组合树。
    pub fn into_inner(self) -> F {
        self.inner
    }
}

impl<F: BridgedMut> FragmentMut for TreeRoot<F> {
    type State = F::State;
    type Action = F::Action;
    type Op = F::Op;

    fn reduce_mut<S>(&self, state: &mut Self::State, action: Self::Action, out: &mut S)
    where
        S: EffectSink<Effect<Self::Action, Self::Op>>,
    {
        // 树世界根缓冲（不限额度）：树内租约协议锚在其上；最终转交由根 cap 兜底。
        // 溢出显形语义与静态域同（见类型 doc「分支预算溢出显形」）。
        let mut tree_buf = EffectBuf::new();
        BridgedMut::reduce_mut(&self.inner, state, action, &mut tree_buf);
        if tree_buf.overflowed() {
            panic!(
                "compose tree branch budget overflow: 组合树溢出 latch 置位，窄视图无传回通道，适配器边界显形（效果整段丢弃、状态不发布）"
            );
        }
        while let Some(effect) = tree_buf.pop_front() {
            out.push(effect);
        }
    }
}

impl<F: BridgedInto> Fragment for TreeRoot<F> {
    type State = F::State;
    type Action = F::Action;
    type Op = F::Op;

    fn reduce(
        &self,
        state: &Self::State,
        action: Self::Action,
        out: &mut EffectWriter<Self::Action, Self::Op>,
    ) -> Self::State {
        // 树世界根缓冲（不限额度）：树内各层预算协议锚在其上；最终额度由
        // store 根 cap 在整段转交时兜底。
        let mut tree_buf = EffectBuf::new();
        let next = BridgedInto::reduce_into(&self.inner, state, action, &mut tree_buf);
        if tree_buf.overflowed() {
            panic!(
                "compose tree branch budget overflow: 组合树溢出 latch 置位，窄视图无传回通道，适配器边界显形（效果整段丢弃、状态不发布）"
            );
        }
        while let Some(effect) = tree_buf.pop_front() {
            out.push(effect);
        }
        next
    }
}

/// 旧 [`Fragment`] → 融合树的**窄世界直通适配器**（#279 案乙拆分）。
///
/// 翻转后 [`Buffered`](skeleton::Buffered) 只活在强世界（租借协议 + 分支预算轴，
/// `BridgedInto`）；融合树（`combine_into!`）要挂旧 fragment 走本适配器：子缓冲
/// 不借父额度（窄视图无额度可读），整段转交由根 cap 兜底——转交超界 ⇒ 根 latch
/// ⇒ store 整段拒绝，全有或全无语义不破。旧效果回调时点保留（先跑完子 reduce
/// 再逐条转交）。
pub struct BufferedInto<F> {
    inner: F,
}

impl<F> BufferedInto<F> {
    /// 包装一个旧 fragment / reducer。
    pub fn new(inner: F) -> Self {
        Self { inner }
    }

    /// 取回被包装的 fragment。
    pub fn into_inner(self) -> F {
        self.inner
    }
}

impl<F: Fragment> FragmentInto for BufferedInto<F> {
    type State = F::State;
    type Action = F::Action;
    type Op = F::Op;

    fn reduce_into<S>(&self, state: &Self::State, action: Self::Action, out: &mut S) -> Self::State
    where
        S: EffectSink<Effect<Self::Action, Self::Op>>,
    {
        // 窄世界直通（无租借协议）：子缓冲不借父额度（窄视图无额度可读），
        // 整段转交由根 cap 兜底（转交超界 ⇒ 根 latch ⇒ store 整段拒绝，不静默
        // 截断）。分支预算轴（with_branch_budget）走强世界 [`Buffered`]。
        let mut child: EffectBuf<Self::Action, Self::Op> = EffectBuf::new();
        let next = self
            .inner
            .reduce(state, action, &mut EffectWriter::from(&mut child));
        while let Some(effect) = child.pop_front() {
            out.push(effect);
        }
        next
    }
}

impl<PS, PA, PO, CS, CA, CO, G, Se, W, U, C, L> BridgedInto
    for Combine<PS, PA, PO, CS, CA, CO, G, Se, W, U, C, L>
where
    G: Fn(&PS) -> &CS,
    Se: Fn(&mut PS, CS),
    W: Fn(CA) -> PA,
    U: Fn(&PA) -> Option<CA>,
    C: Fragment<State = CS, Action = CA, Op = CO>,
    L: Fn(Effect<CA, CO>, &mut EffectWriter<PA, PO>),
    PS: Clone + Send,
    PA: Send,
{
    type State = PS;
    type Action = PA;
    type Op = PO;

    fn reduce_into<S>(&self, state: &PS, action: PA, out: &mut S) -> PS
    where
        S: StagingEffectSink<Effect<PA, PO>>,
    {
        let Some(child_action) = (self.unwrap)(&action) else {
            // miss 留痕（读侧 route_misses）：语义不变——状态克隆原样返回、零效果
            self.route_miss.fetch_add(1, Ordering::Relaxed);
            return state.clone();
        };
        // 组合链预算协作（ADR-0011 §2.2 / issue#235；#279 强世界化后协议锚在
        // 受控 sink 上）：从父 sink 借出额度（借出期间父不可写），子 reduce 返回
        // 后归还未用部分，此后每转交一条再归还一个 credit ⇒ 「父条数 + 子存活
        // 条数」始终 ≤ 本段预算，嵌套组合递归成立（全链 live staging ≤ 总预算）；
        // 子缓冲溢出的事实沿父链传回（StagingEffectSink::mark_overflowed），
        // 框架仍按全有或全无整段拒绝，不静默截断。
        //
        // 子缓冲空态零分配：子 action 实际产效果时才分配一次（稳态零新增分配纪律
        // 约束的是 store 效果转发路径，见 EffectBuf 头注；reducer 禁写共享态——
        // 本地缓冲进出即弃，不违纯函数契约）。
        //
        // 宽度预算（issue#250）分两臂：`None` = 现状（全额借出）；
        // `Some(cap)` = 部分租借（`SinkLease::upto`），子缓冲上限 = 借出量。
        let mut lease = match self.branch_cap {
            None => SinkLease::all(out),
            Some(cap) => SinkLease::upto(out, cap),
        };
        let mut child_out = EffectBuf::new();
        child_out.set_staging_cap(lease.capacity());
        let child_next = self.child.reduce(
            (self.get)(state),
            child_action,
            &mut EffectWriter::from(&mut child_out),
        );
        lease.release_unused(child_out.len());
        // lift_fx 只写视图（#279）：经本层复用缓冲完成上提再转交受控 sink——
        // 转交序 = 子件产出序（逐条，不重排），额度逐条先行释放（release_one），
        // 溢出事实由 drain_map 沿父链传回。复用缓冲容量跨拍保留（稳态零再分配）。
        let mut lifted = EffectBuf::new();
        lease.drain_map(&mut child_out, |effect, sink| match effect {
            // Emit 回灌是子 action 上浮（wrap 的职责），核心代 lifted；
            // Run/Cancel 交 lift_fx 显式上提词表（lift_fx 只会收到这两形）
            Effect::Emit(a) => sink.push(Effect::Emit((self.wrap)(a))),
            effect => {
                (self.lift_fx)(effect, &mut EffectWriter::from(&mut lifted));
                while let Some(lifted_effect) = lifted.pop_front() {
                    sink.push(lifted_effect);
                }
            }
        });
        let mut next = state.clone();
        (self.set)(&mut next, child_next);
        next
    }
}

// ── 融合写入（issue#235 二段）：静态映射 sink + `CombineInto` + `combine_into!` ──

/// 静态映射适配器：子层写 `Effect<CA, CO>`，这里映射成父层效果**直接写父 sink**
/// ——不建中间缓冲、不装箱、不分配、不加锁（ADR-0011 §2.2 / #235 二段）。
///
/// #279 收窄后本类型双面：[`EffectSink`]（只写面，窄世界默认）+
/// [`StagingEffectSink`]（控制面，父 sink 为受控 sink 时的强世界嵌套形态）——
/// 控制面逐层转发给父 sink ⇒ 祖先的 [`SinkLease`] 与本层看到的额度始终一致，
/// 全链 live staging ≤ 预算。
pub struct MapSink<'a, S, E, PE, M> {
    parent: &'a mut S,
    map: M,
    _p: PhantomData<fn(E) -> PE>,
}

impl<'a, S, E, PE, M> MapSink<'a, S, E, PE, M>
where
    S: EffectSink<PE>,
    M: FnMut(E, &mut S),
{
    /// 以 `map` 把子层效果映射进 `parent`。
    pub fn new(parent: &'a mut S, map: M) -> Self {
        Self {
            parent,
            map,
            _p: PhantomData,
        }
    }
}

impl<S, E, PE, M> EffectSink<E> for MapSink<'_, S, E, PE, M>
where
    S: EffectSink<PE>,
    M: FnMut(E, &mut S),
{
    fn push(&mut self, effect: E) {
        (self.map)(effect, self.parent);
    }
}

/// 控制面半边（强世界嵌套形态）：父 sink 是受控 sink 时四方法逐层转发。
impl<S, E, PE, M> StagingEffectSink<E> for MapSink<'_, S, E, PE, M>
where
    S: StagingEffectSink<PE>,
    M: FnMut(E, &mut S),
{
    fn remaining(&self) -> Option<usize> {
        self.parent.remaining()
    }

    fn mark_overflowed(&mut self) {
        self.parent.mark_overflowed();
    }

    fn reserve_staging(&mut self, want: usize) -> usize {
        self.parent.reserve_staging(want)
    }

    fn release_staging(&mut self, n: usize) {
        self.parent.release_staging(n);
    }
}

/// [`combine_into`] 产物：融合写入形态的组合器。
///
/// 与 [`Combine`] 的区别只有效果出参：子件实现 [`FragmentInto`]，其效果经
/// [`MapSink`] 静态映射后**直接写根 sink**（无中间缓冲、无 pop/drain/re-push）。
/// 同时实现旧 [`Fragment`]：被旧 `Reducer` 调用时，根缓冲本身就是 sink ⇒ 同样
/// 走融合路径。
///
/// 与 [`Combine::with_branch_budget`] 的关系是**结构性差异，不是同名 API 缺口**
/// （#327 §1）：融合路径没有中间子 EffectBuf（中间缓冲峰值为零），父 sink 的
/// 根 staging budget 已直接限制最终暂存效果条数，再加同义的 branch count cap
/// 不降低任何峰值。若采用方确有单分支公平份额需求，另行设计基于
/// [`SinkLease::upto`] 的 branch quota sink（须论证不改变根级全有或全无语义），
/// 不要混同内存 cap。
///
/// 「无框架中间缓冲」**≠**「用户 `lift` 闭包不分配」：`lift` 返回的
/// `IntoIterator` 若在回传前自建 `Vec` 等临时对象，属 caller-owned 临时资源，
/// 不受 sink 条数 cap 约束——示例优先用惰性 iterator/map。根 staging budget 是
/// **条数界**，不是字节界。
pub struct CombineInto<PS, PA, PO, CS, CA, CO, G, Se, W, U, C, L, I> {
    get: G,
    set: Se,
    wrap: W,
    unwrap: U,
    child: C,
    lift: L,
    route_miss: AtomicU64,
    _slices: PhantomData<(PS, PA, PO, CS, CA, CO)>,
    _lifted: PhantomData<fn() -> I>,
}

impl<PS, PA, PO, CS, CA, CO, G, Se, W, U, C, L, I>
    CombineInto<PS, PA, PO, CS, CA, CO, G, Se, W, U, C, L, I>
{
    /// 路由 miss 读侧（语义同 [`Combine::route_misses`]）。
    pub fn route_misses(&self) -> u64 {
        self.route_miss.load(Ordering::Relaxed)
    }
}

/// 构造 [`CombineInto`]（六闭包/子件具名形态；宏 `combine_into!` 是便利包装）。
///
/// 产物实现 [`FragmentInto`]（兼 [`Fragment`]）不实现 [`skeleton::Reducer`]：
/// 分片作根 = **E0277 编译期拒绝**（根状态由父 Feature 的 `initial` 显式构造，
/// 分片不造 initial；与 [`combine`] 同一边界）：
///
/// ```compile_fail
/// use skeleton::{Effect, EffectBuf, EffectSink, FragmentInto, Infallible, NoFx};
/// use skeleton_infra::runtime::SyncStore;
///
/// #[derive(Clone, Debug, PartialEq)]
/// struct Parent { child: u32 }
///
/// #[derive(Clone, Debug, PartialEq)]
/// enum PAction { Child(u32) }
///
/// struct Child;
///
/// impl FragmentInto for Child {
///     type State = u32;
///     type Action = u32;
///     type Op = Infallible;
///
///     fn reduce_into<S>(&self, s: &u32, a: u32, _out: &mut S) -> u32
///     where
///         S: EffectSink<Effect<u32, Infallible>>,
///     {
///         s + a
///     }
/// }
///
/// let fragment = skeleton_infra::combine_into!(
///     Child,
///     Parent.child,
///     PAction::Child,
///     discard_effects,
/// );
/// let _store = SyncStore::new(fragment, NoFx); // E0277：CombineInto 只实现 FragmentInto/Fragment，不实现 Reducer
/// ```
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn combine_into<PS, PA, PO, CS, CA, CO, G, Se, W, U, C, L, I>(
    get: G,
    set: Se,
    wrap: W,
    unwrap: U,
    child: C,
    lift: L,
) -> CombineInto<PS, PA, PO, CS, CA, CO, G, Se, W, U, C, L, I>
where
    G: Fn(&PS) -> &CS,
    Se: Fn(&mut PS, CS),
    W: Fn(CA) -> PA,
    U: Fn(&PA) -> Option<CA>,
    C: FragmentInto<State = CS, Action = CA, Op = CO>,
    L: Fn(Effect<CA, CO>) -> I,
    I: IntoIterator<Item = Effect<PA, PO>>,
{
    CombineInto {
        get,
        set,
        wrap,
        unwrap,
        child,
        lift,
        route_miss: AtomicU64::new(0),
        _slices: PhantomData,
        _lifted: PhantomData,
    }
}

impl<PS, PA, PO, CS, CA, CO, G, Se, W, U, C, L, I> FragmentInto
    for CombineInto<PS, PA, PO, CS, CA, CO, G, Se, W, U, C, L, I>
where
    G: Fn(&PS) -> &CS,
    Se: Fn(&mut PS, CS),
    W: Fn(CA) -> PA,
    U: Fn(&PA) -> Option<CA>,
    C: FragmentInto<State = CS, Action = CA, Op = CO>,
    L: Fn(Effect<CA, CO>) -> I,
    I: IntoIterator<Item = Effect<PA, PO>>,
    PS: Clone + Send,
    PA: Send,
{
    type State = PS;
    type Action = PA;
    type Op = PO;

    fn reduce_into<S>(&self, state: &PS, action: PA, out: &mut S) -> PS
    where
        S: EffectSink<Effect<PA, PO>>,
    {
        let Some(child_action) = (self.unwrap)(&action) else {
            // miss 留痕（读侧 route_misses）：语义不变——状态克隆原样返回、零效果。
            self.route_miss.fetch_add(1, Ordering::Relaxed);
            return state.clone();
        };
        let mut sink = MapSink::new(out, |effect: Effect<CA, CO>, parent: &mut S| match effect {
            // Emit 回灌是子 action 上浮（wrap 的职责），核心代 lifted；
            // Run/Cancel 交显式 lift（0/1/多输出，无临时 Vec）。
            Effect::Emit(a) => parent.push(Effect::Emit((self.wrap)(a))),
            effect => {
                for lifted in (self.lift)(effect) {
                    parent.push(lifted);
                }
            }
        });
        let child_next = self
            .child
            .reduce_into((self.get)(state), child_action, &mut sink);
        let mut next = state.clone();
        (self.set)(&mut next, child_next);
        next
    }
}

impl<PS, PA, PO, CS, CA, CO, G, Se, W, U, C, L, I> Fragment
    for CombineInto<PS, PA, PO, CS, CA, CO, G, Se, W, U, C, L, I>
where
    G: Fn(&PS) -> &CS,
    Se: Fn(&mut PS, CS),
    W: Fn(CA) -> PA,
    U: Fn(&PA) -> Option<CA>,
    C: FragmentInto<State = CS, Action = CA, Op = CO>,
    L: Fn(Effect<CA, CO>) -> I,
    I: IntoIterator<Item = Effect<PA, PO>>,
    PS: Clone + Send,
    PA: Send,
{
    type State = PS;
    type Action = PA;
    type Op = PO;

    fn reduce(&self, state: &PS, action: PA, out: &mut EffectWriter<PA, PO>) -> PS {
        // 旧入口：writer 本身就是根 sink 的只写视图（EffectWriter: EffectSink）
        // ⇒ 直接走融合路径（零中间缓冲，根 cap 逐条兜底）。
        FragmentInto::reduce_into(self, state, action, out)
    }
}

/// 融合写入形态的 `combine!`（[`CombineInto`] 的宏包装）。
///
/// **unchecked/legacy 标注（#279 P0-B）**：同 `combine!`——可发 `Run`/`Cancel`
/// 的独立子件应走 checked 入口 `combine_into_checked!`（`namespaces:` 强制）。
///
/// 与 `combine!` 的差别：
/// - 子件须实现 [`FragmentInto`]（旧 fragment 用 `Buffered::new(..)` 显式适配）；
/// - `lift` 返回 `IntoIterator<Item = Effect<PA, PO>>`（0/1/多输出，无临时 Vec）；
/// - **必须显式给出 `lift:` 或 `discard_effects`**——融合路径不做零效果闸的隐式
///   丢弃（静默丢效果的形态只在显式声明处出现）。
///
/// # 组合命名空间声明（issue#163，与 `combine!` 同构，#327 §2）
///
/// fused 路径同样可能把两个各自从 1 计数的子件接进同一 store——namespace
/// collision 风险不因 [`MapSink`] 消失。`namespaces: [("子件名", lo, hi), …]`
/// 在**编译期**断言各子件效果 ID 区间互不相交且不倒置（区间**含两端**；
/// `Run`/`Cancel` 共用同一 id 空间 ⇒ 每个子件只声明一次）。**变体短形态 +
/// `lift:` 与显式形态**都提供 `namespaces:`；`discard_effects` 臂不提供——
/// 丢弃路径没有 `Run`/`Cancel` 出子件，声明无对象。**不写 `namespaces:` =
/// 不校验 = 保持现状**（旧写法一字不动，零运行时开销）。已知边界（#163 继承）：
/// 声明完备性不能自动验证——漏声明某个会产生 `Run`/`Cancel` 的子件不会报错，
/// 组合者须对所有可能产生 Run/Cancel 的子件分配范围；不做自动重编号、不 hash、
/// 不改 [`skeleton::EffectId`] 表示。
///
/// ```
/// use skeleton::{Effect, EffectBuf, EffectSink, EffectId, FragmentInto};
///
/// struct Timer;
///
/// impl FragmentInto for Timer {
///     type State = u32;
///     type Action = u32;
///     type Op = u64;
///     fn reduce_into<S>(&self, s: &u32, a: u32, out: &mut S) -> u32
///     where
///         S: EffectSink<Effect<u32, u64>>,
///     {
///         out.push(Effect::Run { id: EffectId::new(u64::from(a) + 1), op: u64::from(a) });
///         s + a
///     }
/// }
///
/// #[derive(Clone, Debug, PartialEq)]
/// struct Parent { timer: u32, http: u32 }
///
/// #[derive(Clone, Debug, PartialEq)]
/// enum PAction { Timer(u32), Http(u32) }
///
/// fn timer_fragment() -> impl FragmentInto<State = Parent, Action = PAction, Op = u64> {
///     // lift 把子 Run/Cancel 重建为父效果（Run/Cancel 不携带 action，两层词表同形；
///     // 测试外生产代码优先惰性 iterator——Vec 会引入 caller-owned 临时分配）。
///     let passthrough = |e: Effect<u32, u64>| -> Vec<Effect<PAction, u64>> {
///         match e {
///             Effect::Run { id, op } => vec![Effect::Run { id, op }],
///             Effect::Cancel { id } => vec![Effect::Cancel { id }],
///             _ => Vec::new(), // Emit 到不了 lift；词表演进臂
///         }
///     };
///     skeleton_infra::combine_into!(
///         Timer,
///         Parent.timer,
///         PAction::Timer,
///         lift: passthrough,
///         // 本装配点全部子件自报区间（timer 0..=999，http 1000..=1999）
///         namespaces: [("timer", 0, 999), ("http", 1000, 1999)],
///     )
/// }
/// # let _ = timer_fragment;
/// ```
///
/// 重叠在编译期即被拒（同一个 const validator）：
///
/// ```compile_fail
/// # use skeleton::{Effect, EffectBuf, EffectSink, EffectId, FragmentInto};
/// # struct Timer;
/// # impl FragmentInto for Timer {
/// #     type State = u32;
/// #     type Action = u32;
/// #     type Op = u64;
/// #     fn reduce_into<S>(&self, s: &u32, a: u32, out: &mut S) -> u32
/// #     where
/// #         S: EffectSink<Effect<u32, u64>>,
/// #     {
/// #         s + a
/// #     }
/// # }
/// # #[derive(Clone, Debug, PartialEq)] struct Parent { timer: u32 }
/// # #[derive(Clone, Debug, PartialEq)] enum PAction { Timer(u32) }
/// # fn f() -> impl FragmentInto<State = Parent, Action = PAction, Op = u64> {
/// # let passthrough = |e: Effect<u32, u64>| -> Vec<Effect<PAction, u64>> {
/// #     match e {
/// #         Effect::Run { id, op } => vec![Effect::Run { id, op }],
/// #         Effect::Cancel { id } => vec![Effect::Cancel { id }],
/// #         _ => Vec::new(),
/// #     }
/// # };
/// skeleton_infra::combine_into!(
///     Timer,
///     Parent.timer,
///     PAction::Timer,
///     lift: passthrough,
///     namespaces: [("timer", 0, 999), ("http", 500, 1499)], // ERROR: 与 timer 相交
/// )
/// # }
/// ```
///
/// 倒置区间同理被拒（空区间会让重叠校验对全部 id 静默失效，#163 判定语义）：
///
/// ```compile_fail
/// # use skeleton::{Effect, EffectBuf, EffectSink, EffectId, FragmentInto};
/// # struct Timer;
/// # impl FragmentInto for Timer {
/// #     type State = u32;
/// #     type Action = u32;
/// #     type Op = u64;
/// #     fn reduce_into<S>(&self, s: &u32, a: u32, out: &mut S) -> u32
/// #     where
/// #         S: EffectSink<Effect<u32, u64>>,
/// #     {
/// #         s + a
/// #     }
/// # }
/// # #[derive(Clone, Debug, PartialEq)] struct Parent { timer: u32 }
/// # #[derive(Clone, Debug, PartialEq)] enum PAction { Timer(u32) }
/// # fn f() -> impl FragmentInto<State = Parent, Action = PAction, Op = u64> {
/// # let passthrough = |e: Effect<u32, u64>| -> Vec<Effect<PAction, u64>> {
/// #     match e {
/// #         Effect::Run { id, op } => vec![Effect::Run { id, op }],
/// #         Effect::Cancel { id } => vec![Effect::Cancel { id }],
/// #         _ => Vec::new(),
/// #     }
/// # };
/// skeleton_infra::combine_into!(
///     Timer,
///     Parent.timer,
///     PAction::Timer,
///     lift: passthrough,
///     namespaces: [("timer", 999, 0)], // ERROR: lo > hi（区间倒置）
/// )
/// # }
/// ```
/// **checked 组合入口（融合形态，#279 P0-B）**：`namespaces:` 强制，语义同
/// `combine_checked!`；unchecked 路径保留为 `combine_into!`。
///
/// ```
/// # use skeleton::{Effect, EffectWriter, EffectId, FragmentInto};
/// # struct Timer;
/// # impl FragmentInto for Timer {
/// #     type State = u32; type Action = u32; type Op = u64;
/// #     fn reduce_into<S>(&self, s: &u32, a: u32, out: &mut S) -> u32
/// #     where S: skeleton::EffectSink<Effect<u32, u64>> {
/// #         out.push(Effect::Run { id: EffectId::new(u64::from(a) + 1), op: u64::from(a) });
/// #         s + a
/// #     }
/// # }
/// # #[derive(Clone, Debug, PartialEq)] struct Parent { timer: u32 }
/// # #[derive(Clone, Debug, PartialEq)] enum PAction { Timer(u32) }
/// let frag = skeleton_infra::combine_into_checked!(
///     Timer,
///     Parent.timer,
///     PAction::Timer,
///     lift: |e: Effect<u32, u64>| {
///         core::iter::once(match e {
///             Effect::Run { id, op } => Effect::Run { id, op },
///             Effect::Cancel { id } => Effect::Cancel { id },
///             _ => unreachable!("Run/Cancel 出子件"),
///         })
///     },
///     namespaces: [("timer", 0, 999)],
/// );
/// # let _ = frag;
/// ```
#[macro_export]
macro_rules! combine_into_checked {
    // 变体短形态 + lift + namespaces（checked 必填）
    ($child:expr, $state:ident . $field:ident, $pa:ident :: $variant:ident,
        lift: $lift:expr,
        namespaces: [$(($ns_name:literal, $ns_lo:expr, $ns_hi:expr)),* $(,)?] $(,)?) => {{
        const _: () = assert!(
            matches!(
                $crate::compose::validate_effect_namespaces(&[
                    $($crate::compose::EffectNamespace::new($ns_name, $ns_lo, $ns_hi)),*
                ]),
                Ok(())
            ),
            "combine_into_checked!: 子件声明的效果 ID 命名空间重叠或区间倒置 —— 独立子件不自动可组合"
        );
        $crate::combine_into!(
            $child,
            $state . $field,
            $pa :: $variant,
            lift: $lift,
            namespaces: [$(($ns_name, $ns_lo, $ns_hi)),*],
        )
    }};
    // 显式形态 + lift + namespaces（checked 必填）
    ($child:expr, $state:ident . $field:ident,
        wrap: $wrap:expr, unwrap: $unwrap:expr, lift: $lift:expr,
        namespaces: [$(($ns_name:literal, $ns_lo:expr, $ns_hi:expr)),* $(,)?] $(,)?) => {{
        const _: () = assert!(
            matches!(
                $crate::compose::validate_effect_namespaces(&[
                    $($crate::compose::EffectNamespace::new($ns_name, $ns_lo, $ns_hi)),*
                ]),
                Ok(())
            ),
            "combine_into_checked!: 子件声明的效果 ID 命名空间重叠或区间倒置 —— 独立子件不自动可组合"
        );
        $crate::combine_into!(
            $child,
            $state . $field,
            wrap: $wrap,
            unwrap: $unwrap,
            lift: $lift,
            namespaces: [$(($ns_name, $ns_lo, $ns_hi)),*],
        )
    }};
}

#[macro_export]
macro_rules! combine_into {
    // 变体短形态 + lift + 显式命名空间声明（issue#163，与 combine! 同构）：各子件
    // 自报效果 ID 区间，装配期**编译期**校验（重叠/倒置 = 编译错误）。不写
    // namespaces: 走下面那臂 ⇒ 未声明路径的展开一字不变。discard_effects 臂不
    // 提供 namespaces:——丢弃路径没有 Run/Cancel 出子件，声明无对象。
    ($child:expr, $state:ident . $field:ident, $pa:ident :: $variant:ident,
        lift: $lift:expr,
        namespaces: [$(($ns_name:literal, $ns_lo:expr, $ns_hi:expr)),* $(,)?] $(,)?) => {{
        const _: () = assert!(
            matches!(
                $crate::compose::validate_effect_namespaces(&[
                    $($crate::compose::EffectNamespace::new($ns_name, $ns_lo, $ns_hi)),*
                ]),
                Ok(())
            ),
            "combine_into!: 子件声明的效果 ID 命名空间重叠或区间倒置 —— 独立子件不自动可组合；让各 namespaces: 区间互不相交（Run/Cancel 共用同一 id 空间），或去掉 namespaces: 放弃校验（见 skeleton::EffectId 文档「组合纪律」）"
        );
        $crate::combine_into!(
            $child,
            $state . $field,
            $pa :: $variant,
            lift: $lift,
        )
    }};
    // 变体短形态 + 显式 lift
    ($child:expr, $state:ident . $field:ident, $pa:ident :: $variant:ident,
        lift: $lift:expr $(,)?) => {
        $crate::compose::combine_into(
            |p: &$state| &p.$field,
            |p: &mut $state, c| p.$field = c,
            $pa::$variant,
            |p: &$pa| match p {
                $pa::$variant(c) => Some(c.clone()),
                _ => None,
            },
            $child,
            $lift,
        )
    };
    // 变体短形态 + 显式丢弃（数据丢失决定在调用点显形）
    ($child:expr, $state:ident . $field:ident, $pa:ident :: $variant:ident,
        discard_effects $(,)?) => {
        $crate::compose::combine_into(
            |p: &$state| &p.$field,
            |p: &mut $state, c| p.$field = c,
            $pa::$variant,
            |p: &$pa| match p {
                $pa::$variant(c) => Some(c.clone()),
                _ => None,
            },
            $child,
            |_discarded| ::core::iter::empty(),
        )
    };
    // 显式形态 + lift + 显式命名空间声明（issue#163，与 combine! 同构）
    ($child:expr, $state:ident . $field:ident,
        wrap: $wrap:expr, unwrap: $unwrap:expr, lift: $lift:expr,
        namespaces: [$(($ns_name:literal, $ns_lo:expr, $ns_hi:expr)),* $(,)?] $(,)?) => {{
        const _: () = assert!(
            matches!(
                $crate::compose::validate_effect_namespaces(&[
                    $($crate::compose::EffectNamespace::new($ns_name, $ns_lo, $ns_hi)),*
                ]),
                Ok(())
            ),
            "combine_into!: 子件声明的效果 ID 命名空间重叠或区间倒置 —— 独立子件不自动可组合；让各 namespaces: 区间互不相交（Run/Cancel 共用同一 id 空间），或去掉 namespaces: 放弃校验（见 skeleton::EffectId 文档「组合纪律」）"
        );
        $crate::combine_into!(
            $child,
            $state . $field,
            wrap: $wrap,
            unwrap: $unwrap,
            lift: $lift,
        )
    }};
    // 显式形态 + lift
    ($child:expr, $state:ident . $field:ident,
        wrap: $wrap:expr, unwrap: $unwrap:expr, lift: $lift:expr $(,)?) => {
        $crate::compose::combine_into(
            |p: &$state| &p.$field,
            |p: &mut $state, c| p.$field = c,
            $wrap,
            $unwrap,
            $child,
            $lift,
        )
    };
}
