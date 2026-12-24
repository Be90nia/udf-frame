//! # std-ext
//!
//! 常驻生态标准件（批 5-1/5-2 自 skeleton-infra 物理拆出，切面决策见 ADR 0004）：十四域——十三域零门常驻
//! （本体纯 std）+ 两道依赖隔离门（依赖形态决策见 ADR 0007）：`json` 域
//! （`json` feature 引 serde_json——P1-9 拍板，主营仓 xray-conf 上浮）+
//! `id` 域凭据级 `RandomId` 面（`random` feature 引 getrandom——issue#1-4
//! 消费方凭据面需求，PM 拍板 2026-10-28）。
//!
//! 分层方向：`skeleton`（最底层契约）← **`std-ext`（本 crate，散件）** ←
//! `skeleton-infra`（核+胶水，反向依赖本 crate）。本 crate 内部自闭合：
//! retry→`crate::backoff`+`crate::clock`；ratelimit→`crate::retry`+`crate::clock`；
//! scheduler/cache/id 消费 `skeleton::clock` 时间源契约。
//!
//! feature 指南（默认面 = 十三域零门常驻，`json` 域需显式开 `json` 门、
//! 凭据级 `RandomId` 需显式开 `random` 门；`--no-default-features` 同面——
//! 常驻件无门控）：
//!
//! | 域 | 面 |
//! |---|---|
//! | （常驻，零 feature） | `text`：UTF-8 解码与字符边界截断 + case 转换（ASCII 词界）+ 编辑距离（字节面） |
//! | （常驻，零 feature） | `backoff`：确定性退避计算 |
//! | （常驻，零 feature） | `fsx`：文件系统受控子集（walk 惰性遍历/copy_tree/rm_all/temp_dir_in + atomic_write 崩溃安全原子写） |
//! | （常驻，零 feature） | `encode`：hex/base64/BOM/UTF-16 编解码（显式策略，禁静默） |
//! | （常驻，零 feature） | `hash`：确定性哈希（`stable64`=FNV-1a 64（RFC 9923）+ `xxh64`=XXH64 spec v0.2.0；算法集版本化=稳定承诺） |
//! | （常驻，零 feature） | `iter`：迭代器扩展精选（zip_longest 显式三态/interleave/minmax 三态/dedup_by 连续去重/process_results 错误短路；itertools 语义子集，std 缺位面） |
//! | `json` | `json`：JSON 双模解码（RFC 8259 严格 / 注释容忍对齐 Go json_reader；64MiB 输入上限 fail-visible + 行列位置错误；P1-9 自 xray-conf 上浮） |
//! | （常驻，零 feature） | `paths`：路径归一/相对化/containment（Windows verbatim 兼容）+ 家目录/XDG 用户基目录解析（env 面，零 IO 不创建） |
//! | （常驻，零 feature） | `clock`：时长人读格式化 + RFC 3339 双向（时间源契约 `Clock`/`SystemClock`/`MockClock` 住 `skeleton::clock`，批 1 契约真下沉） |
//! | （常驻，零 feature） | `retry`：同步 + 异步重试编排（政策显式/full-jitter 默认可注入/次数+预算双闸/fail-visible 耗尽回灌；`retry_async`+`AsyncSleeper` 注入式异步面零运行时依赖；退避计算用 `crate::backoff`） |
//! | （常驻，零 feature） | `scheduler`：同步任务调度器（after/every；MockClock 确定性 tick 内核 + Z Owner+Backup 双观察者 `park`/`park_timeout` 驱动线程（Wake Gate Mutex，非 Condvar，空堆无限 park 零轮询）；锚定周期超载退化固定延迟，无补发；驱动启动失败可观察——`try_spawn_worker` → `io::Result`，失败零残留） |
//! | （常驻，零 feature） | `ratelimit`：令牌桶限流（突发预算 + 恒速回填；满桶启动；MockClock 确定性令牌时间线 + Sleeper 锁外睡到再查，零自旋） |
//! | （常驻，零 feature） | `cache`：LRU+TTL 缓存（O(1) get/insert 索引 arena 双向链零 unsafe；get=touch/peek 不 touch；TtlCache 逐条 expire-after-write + 惰性过期 fail-visible 计数；单线程 `&mut` 面 + `SyncLruCache`/`SyncTtlCache` 并发薄包装（`&self`+内部 Mutex，语义一致）） |
//! | （常驻，零 feature） | `id`：UUIDv7 确定性变体时间有序 id（RFC 9562 §5.7 布局；指纹+挂钟毫秒→同指纹严格递增/跨毫秒时间序/回拨停走；同毫秒 4096 配额耗尽 fail-closed；指纹派生推荐 `crate::hash::stable64`）；凭据级 `RandomId`（UUIDv4，OS CSPRNG 直通 fail-closed 禁弱熵回退）在 `random` 门后 |
//! | `log-embed` | 行为域 tracing 埋点（六域 46 调用点：retry 14/cache 11/scheduler 11/fsx 5/ratelimit 4/iter 1；backoff 纯算术零事件（#202）；口径=`embed_event!` 宏调用点，排除宏定义/文档注释/全部 `#[cfg(test)]` 测试项（含 `#[cfg(all(test, ...))]`）；默认关=宏消除零依赖零开销；target 沿用 `skeleton::<domain>[::<phase>]` 稳定观测契约；口径复测 2026-12-23） |
//!
//! ## cache 域锁边界契约（共享面 = 键 `Hash` 在锁外，`Eq`/`V::clone` 仍在锁内）
//!
//! `cache` 域共享面（[`cache::SyncLruCache`]/[`cache::SyncTtlCache`]）用**一把
//! `Mutex`** 串行化状态变更。#251 预哈希索引（`HashMap<u64, u32>` + 槽内冲突
//! 链）把**键 `Hash` 全部移出锁**：查询指纹在取锁前由调用方线程算好（每缓存
//! 随机种子 FNV-1a 64），删除路径消费槽存指纹（零用户 `Hash`、零用户代码）；
//! `K::clone` 路径随之**结构性消失**（map 不再存键副本，issue#80 的目标以更强
//! 形式达成；`K: Clone` bound 保留）。仍在临界区内执行的用户代码两类，实现
//! 必须**快、不 panic、不得重入同一个缓存**：
//!
//! - **键 `Eq` 在锁内**（issue#82 剩余面）：`K::Eq`/`Q::Eq`（`Borrow<Q>` 路径）
//!   在指纹相等候选槽上做全键比较；
//! - **读路径 `V::clone` 在锁内**（issue#83）：`get`/`peek` 返 owned 值 ⇒
//!   `V::clone` 在内部 mutex 下执行（Arc 化移锁外与「remove/pop_lru 移动出
//!   owned `V`、不需 `V: Clone`」的公开契约冲突，否决记录见模块文档）。
//!
//! 既有 API 属性未被改动：`remove`/`pop_lru` 仍**移动出 owned `V`**、**不需要
//! `V: Clone`**。单线程面（[`cache::LruCache`]/[`cache::TtlCache`]）**无共享
//! mutex** ⇒ 无锁内问题，`Hash`/`Eq` 在调用方栈上同步执行。逐条细则见
//! `cache` 模块文档「锁边界契约」。

// ── log-embed 埋点宏（feature 门控唯一通道；文本作用域，先于全部模块声明）──
//
// **同步责任**：本宏与 `skeleton-infra/src/lib.rs` 的 `embed_event!` 为文本
// 副本（逐字镜像，含两侧 cfg 臂）——修改任一副本必须同批镜像另一份，漏同步
// = 两 crate 埋点行为分叉（ADR 0005 §埋点宏：单源化评估可行但劣化面更大，
// 维持双副本）。
// 开（`log-embed`）：转发 `tracing::event!`；关（默认）：展开为空——字段
// 表达式（含为事件新算的量）随之消失，tracing 依赖不存在（cargo tree 零
// tracing 证明）。埋点纪律：
//
// - **只埋行为决策点**（register/cancel/fire/裁决/拒绝/等待分段），禁埋纯
//   计算路径（backoff_delay 的 debug 入参事件是派单契约显式点）；
// - **字段化禁格式化**：字段只收数值/布尔/静态串，禁 format!/Display（昂贵
//   格式化在订阅方兴趣确认后才求值是 tracing 语义，但调用点不得引入分配面）；
// - **关联序号进字段**：seq（scheduler 堆条目）/attempt（retry 轮次）/
//   round（ratelimit 阻塞重查轮）承载跨事件关联，不起 span；
// - **target 规范**：域=`skeleton::<domain>`，子流程=`skeleton::<domain>::
//   <phase>`——EnvFilter `skeleton::retry=debug` 按流程开，`skeleton=info`
//   按域开；级别规范（正常流转=debug / 异常路径=warn / 终态=info）文档化在
//   各模块头注。
#[cfg(feature = "log-embed")]
static EMBEDDED_EVENT_PANIC_COUNT: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// Number of embedded tracing events whose host subscriber panicked.
///
/// This counter saturates at `u64::MAX`. It is available only when the
/// `log-embed` feature is enabled. The counter is diagnostic; it never changes
/// the result of the operation that emitted the event.
#[cfg(feature = "log-embed")]
pub fn embedded_event_panic_count() -> u64 {
    EMBEDDED_EVENT_PANIC_COUNT.load(std::sync::atomic::Ordering::Relaxed)
}

/// Run one embedded event behind a panic boundary. This is panic containment only:
/// tracing subscribers still run synchronously on the emitting thread and must be
/// fast/non-blocking. It does not make emission under a library lock safe, and
/// `panic=abort` cannot be contained.
#[cfg(feature = "log-embed")]
#[inline]
fn emit_embedded_event(emit: impl FnOnce()) {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(emit)).is_err() {
        let _ = EMBEDDED_EVENT_PANIC_COUNT.fetch_update(
            std::sync::atomic::Ordering::Relaxed,
            std::sync::atomic::Ordering::Relaxed,
            |count| Some(count.saturating_add(1)),
        );
        #[cfg(all(test, feature = "log-embed"))]
        embedded_event_panic_window::note_counted_panic();
    }
}

/// 测试窗口（仅单元测试构建）：**本线程**自武装起被计数的 subscriber panic 次数。
/// 进程级计数 `embedded_event_panic_count` 会被同二进制并行邻居测试的 panic
/// 抬高，钉不出「恰好 +1」；开关与计数同住线程局部（const 初始化、无惰性分配），
/// 邻居线程的 panic 天然不进窗。进程级计数本身不因本窗口改变语义。
#[cfg(all(test, feature = "log-embed"))]
mod embedded_event_panic_window {
    use std::cell::Cell;

    thread_local! {
        static WINDOW: Cell<Option<u64>> = const { Cell::new(None) };
    }

    /// 在调用线程上武装窗口（窗内计数从 0 起）。
    pub(crate) fn arm() {
        WINDOW.with(|window| window.set(Some(0)));
    }

    /// 收窗并取走窗内计数；本线程未武装则为 `None`。
    pub(crate) fn take() -> Option<u64> {
        WINDOW.with(|window| window.replace(None))
    }

    /// 计数钩子：进程级计数 +1 之后调用；仅本线程窗口已武装时累加。
    pub(crate) fn note_counted_panic() {
        // 线程析构期 TLS 已销毁 ⇒ 放弃记账（窗口随之不可读），不得 panic。
        let _ = WINDOW.try_with(|window| {
            if let Some(count) = window.get() {
                window.set(Some(count.saturating_add(1)));
            }
        });
    }
}

#[cfg(feature = "log-embed")]
macro_rules! embed_event {
    (debug, target: $target:expr, $($rest:tt)*) => {
        $crate::emit_embedded_event(|| {
            ::tracing::event!(target: $target, ::tracing::Level::DEBUG, $($rest)*)
        })
    };
    (info, target: $target:expr, $($rest:tt)*) => {
        $crate::emit_embedded_event(|| {
            ::tracing::event!(target: $target, ::tracing::Level::INFO, $($rest)*)
        })
    };
    (warn, target: $target:expr, $($rest:tt)*) => {
        $crate::emit_embedded_event(|| {
            ::tracing::event!(target: $target, ::tracing::Level::WARN, $($rest)*)
        })
    };
}
#[cfg(not(feature = "log-embed"))]
macro_rules! embed_event {
    ($($tt:tt)*) => {};
}

pub mod backoff;
pub mod cache;
pub mod clock;
pub mod encode;
pub mod fsx;
pub mod hash;
pub mod id;
pub mod iter;
#[cfg(feature = "json")]
pub mod json;
pub mod paths;
pub mod ratelimit;
pub mod retry;
pub mod scheduler;
pub mod text;

#[cfg(all(test, feature = "log-embed"))]
mod embedded_event_panic_tests {
    use super::*;
    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Metadata};

    struct PanicSubscriber;

    impl tracing::Subscriber for PanicSubscriber {
        fn enabled(&self, _: &Metadata<'_>) -> bool {
            true
        }

        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }

        fn record(&self, _: &Id, _: &Record<'_>) {}

        fn record_follows_from(&self, _: &Id, _: &Id) {}

        fn event(&self, _: &Event<'_>) {
            panic!("injected host tracing subscriber panic");
        }

        fn enter(&self, _: &Id) {}

        fn exit(&self, _: &Id) {}
    }

    #[test]
    fn embedded_event_contains_subscriber_panic_and_counts_it() {
        // 精确「恰好 +1」只对线程局部窗口成立：进程级计数是 crate 级全局，同二进制
        // 并行邻居测试的 panic 也会抬高它，故对进程级只钉「严格增加」这一可判定方向。
        embedded_event_panic_window::arm();
        let before = embedded_event_panic_count();
        tracing::subscriber::with_default(PanicSubscriber, || {
            embed_event!(debug, target: "skeleton::telemetry_test", marker = 1);
        });
        assert_eq!(
            embedded_event_panic_window::take(),
            Some(1),
            "本线程窗口内 subscriber panic 恰计一次"
        );
        assert!(
            embedded_event_panic_count() > before,
            "进程级计数同样记到这次 panic，且 panic 不穿出发射调用"
        );
    }

    /// 邻居隔离（确定性握手，禁 sleep）：窗口武装后，N 个邻居线程各触发一次会抬高
    /// 进程级计数的 subscriber panic，全部 join 落定后本线程再触发恰一次——窗内
    /// 计数必须恰为 1（邻居的 panic 不进本线程窗口），进程级计数至少增加 N。
    #[test]
    fn panics_on_neighbor_threads_stay_out_of_the_armed_window() {
        const NEIGHBORS: u64 = 4;

        embedded_event_panic_window::arm();
        let global_before = embedded_event_panic_count();
        std::thread::scope(|scope| {
            for _ in 0..NEIGHBORS {
                scope.spawn(|| {
                    tracing::subscriber::with_default(PanicSubscriber, || {
                        embed_event!(debug, target: "skeleton::telemetry_test", marker = 1);
                    });
                });
            }
        });
        let after_neighbors = embedded_event_panic_count();

        tracing::subscriber::with_default(PanicSubscriber, || {
            embed_event!(debug, target: "skeleton::telemetry_test", marker = 1);
        });

        assert!(
            after_neighbors - global_before >= NEIGHBORS,
            "邻居的 panic 必须真被引发并抬高进程级计数"
        );
        assert_eq!(
            embedded_event_panic_window::take(),
            Some(1),
            "窗内只计本线程那一次：邻居线程的 panic 不得进窗"
        );
    }
}
