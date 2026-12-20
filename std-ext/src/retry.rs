//! 重试编排：政策显式、确定性退避、fail-visible 耗尽回灌；同步/异步双面。
//!
//! 常驻零依赖件：纯 std，无 feature 门。行为面的「编排半」——退避计算在
//! [`crate::backoff`]（只算延迟），时间源在 [`skeleton::clock`]，本件把三者接
//! 成循环。同步面 [`retry`]/[`retry_if`]，异步面 [`retry_async`]/
//! [`retry_if_async`]——调用形 `retry::retry(...)` 等，函数与类型均经模块
//! 路径使用，不进 crate 根 re-export（避免与模块名撞名）。
//!
//! 姿态（骨架哲学 fail-visible/显式策略/禁静默）：
//!
//! - **政策显式**：次数/退避/预算在 [`RetryPolicy`] 构造期一次定死，非法值
//!   构造期 fail-closed panic（测试写错了就炸，不静默）——零退避=忙等风暴
//!   （`base` 与 `max_delay` 两个参数都拒零：上限为零同样把每次退避压成零），
//!   零次数=静默不执行，都不放行；
//! - **可重试判定显式可选**：[`retry`] 默认全可重试；按错误类分流走
//!   [`retry_if`]（判定器独立参数，不藏进政策对象——政策保持 `Copy`、
//!   判定器不装箱）；
//! - **耗尽回灌标准形**：[`RetryError`] 带 `attempts` + `last`（backoff.rs
//!   预告的标准形），末次错误原样在手，禁包装吞类型；
//! - **panic 非 error**：op panic 原样传播（同步同线程无任务边界，转 Err
//!   反而污染语义）；panic 不计次、不重试、不睡眠；
//! - **full jitter 内建禁关**（issue#1-2 armor ①；AWS "Exponential Backoff
//!   and Jitter"：无抖动的同步节拍=重试风暴）：退避值算出后经政策内抖动源
//!   映射再睡，默认 [`full_jitter`]（std `RandomState` 派生，非密码学熵面）；
//!   [`RetryPolicy::with_jitter`] 注入恒等源换回确定性回放（MockClock 测试
//!   口径）。[`crate::backoff`] 仍纯确定性——抖动只发生在编排层；
//! - **异步取消安全**：[`AsyncSleeper`] 零三方（RPITIT+Send，不留 tokio），
//!   运行时定时器由调用方对接；sleep 内联 await——外层 future drop 即全停
//!   （在途 sleep future 连带 drop，无 spawn 逃逸，armor 表钉死）；
//! - **幂等假定红线**：retry 默认假定 op 幂等；非幂等操作必须自备显式 ack
//!   路径（如 idempotency key 重签，Stripe 先例），否则重试=双扣/双写。
//!
//! 坑面 armor（每坑一测，见 `tests/retry.rs`）：
//!
//! | 坑 | armor |
//! |---|---|
//! | 无限重试 | 次数闸构造期必填 ≥1，先于睡眠裁决 |
//! | 预算漏计 | 预算测量与退避睡眠同钟（[`Sleeper`] 超 trait 绑 [`Clock`]，错配在类型层不可表达）；异步面预算口径差异见 [`retry_async`] 文档 |
//! | 不可重试错误重试 | 判定器先于睡眠，拒绝即停 |
//! | 退避为零风暴 | base=0 与 max_delay=0 均构造期拒绝（上限为零把退避压成零，issue#114/#147） |
//! | 只配次数不配预算=风暴面 | 文档红线（[`RetryPolicy::with_budget`]）；双闸先到先停（`deadline_and_attempts_both_bound_retries`） |
//! | 重试越过预算 deadline（睡过线再跑一轮） | #251 预算投影：「已耗时 + 即将睡眠 ≥ budget」⇒ 不睡直接停；#304 醒后闸：睡醒后下一次 op 前实测复检，oversleep/事件阻塞越线即停——op 恒不越线开跑（`no_attempt_after_budget_deadline` + `async_no_attempt_after_budget_deadline` + `no_attempt_after_oversleep_past_budget_deadline` + `async_no_attempt_after_oversleep_past_budget_deadline`） |
//! | 无 jitter 同步节拍→重试风暴 | full jitter 内建禁关、源=RandomState 派生（`full_jitter_within_half_open_range` + `retry_delays_are_jittered`） |
//! | 取消后仍重试 | sleep 内联 await，外层 future drop 即全停（`dropped_retry_stops_entirely`）；sync 循环被次数/预算双闸强制有界 |
//! | 真实 sleep 不可测 | [`Sleeper`] 注入，[`MockClock`] 实现=虚拟推进，时间线零 sleep 逐毫秒断言 |
//! | panic 当错误重试 | panic 原样传播（见上） |
//! | 非幂等操作被盲重试 | 文档红线：retry 默认假定幂等，非幂等需显式 ack 路径（issue#1-2 定案：本批落文档，不落类型门） |
//! | 末次错误被吞 | Exhausted/OutOfBudget 原样回灌 last + into_last（`last_error_is_reported_not_swallowed`） |
//!
//! 裁决序（每次失败后、睡眠前）：次数 → 可重试 → 预算；不为不会发生的
//! 重试付出等待。
//!
//! log-embed 埋点（`log-embed` feature，默认关=宏消除零开销）：target
//! `skeleton::retry::{attempt,verdict,backoff}`。级别规范（骨架默认：正常
//! 流转=debug / 异常路径=warn / 终态=info）：尝试结束=debug（事件在 op 返回后
//! 发，承载 attempt 序号）；重试放行（异常路径「重试发生」）=warn，backoff_ms
//! 字段带退避时长；停机终态（次数到顶/判定拒绝/预算耗尽）=info；退避截平
//! （base>max 线性值越过上限）=warn（target `...::backoff`，linear_ms→capped_ms）。
//! attempt 序号进字段承载循环内跨事件关联，不起 span。
//!
//! **埋点不参与语义（issue#204）**：每个事件都在对应动作/结果落地之后发——op 先
//! 调用、typed `RetryError` 先成形、退避睡眠先完成，事件才发；订阅者 panic 被宏的
//! catch_unwind 边界吞掉并计数（`embedded_event_panic_count`），订阅者阻塞只能推迟
//! 后续动作、不能跳过它。预算口径仍读注入钟（同步）/墙钟（异步）：同步面注入钟不
//! 因遥测走动 ⇒ 遥测耗时不计入 elapsed；异步面墙钟把遥测耗时算进预算 ⇒ 只会更早
//! 停机，绝不会多试一次。剩余限制：同步订阅者在事件点仍占用调用线程（不影响结果，
//! 只影响该事件点之后的时间线）。
//!
//! 性能锚（2026-10-16 批 2-b 定性，release/std Instant 粗测，详见
//! retry 域性能锚（本地留存，未入库））：不可重试快路径零分配零睡眠（判定即返，
//! 循环体无 Box/Vec/String）；首试成功编排税 ~11ns/次、不可重试快路径
//! ~11ns/次、单次重试（含一次 MockClock 虚拟睡眠）~25ns/次；④-⑦ n/a
//! （纯 std 同步域，无并发/内存维度）。

use std::collections::hash_map::RandomState;
use std::fmt;
use std::future::Future;
use std::hash::{BuildHasher, Hasher};
use std::thread;
use std::time::{Duration, Instant};

use crate::backoff::backoff_delay;
use crate::clock::format_duration;
use skeleton::clock::{Clock, MockClock, SystemClock};

/// 睡眠口：退避等待唯一通道，与读钟同源绑定（超 trait [`Clock`]——预算
/// 测量与退避睡眠恒同一时间线，测试错配在类型层不可表达）。
///
/// 生产用 [`SystemClock`]（线程阻塞），测试注入 [`MockClock`]（虚拟推进，
/// 零真实 sleep，时间线逐纳秒可断言）。
///
/// 极长时长边界（G27-D6 裁决采 (b) 案，零产品码）：[`SystemClock`] 后端
/// 只委托 `thread::sleep`，平台对极长时长（`Duration::MAX` 量级）能否表达
/// 并足额睡眠属平台实现细节，本 crate 未做真实平台集成验证、不作平台
/// 承诺（足额等待合同语义归 G28 单点定义，此处不另设第二套）。跨平台
/// 确定性的等待上界应经预算闸（[`RetryPolicy::with_budget`]）约束，
/// 不依赖极长退避一次性睡满。
pub trait Sleeper: Clock {
    /// 足额等待 `d`（欠睡=退避语义失真；实现禁静默缩短）。
    fn sleep(&self, d: Duration);
}

impl Sleeper for SystemClock {
    fn sleep(&self, d: Duration) {
        thread::sleep(d);
    }
}

impl Sleeper for MockClock {
    fn sleep(&self, d: Duration) {
        self.advance(d);
    }
}

/// 抖动源：把政策退避值映射为实际睡眠时长（重试函数睡前调用一次）。
///
/// 非捕获闭包与 `fn` 项自动 coercing——测试注入恒等源写 `.with_jitter(|d| d)`。
pub type JitterFn = fn(Duration) -> Duration;

/// full jitter（默认抖动源）：均匀映射进 `[0, d)` 半开区间（AWS "Exponential
/// Backoff and Jitter" 公式的 `sleep = random(0, d)` 形）。
///
/// 熵源 = std `RandomState`（每实例随机种子，零三方）；**非密码学熵面**，
/// 勿用于任何安全用途。`d` 为零返回零。
///
/// **值域 = 整个 `Duration` 域**（issue#156）：采样在 `d.as_nanos()`（`u128`）
/// 上做模归约，`d` 超过 `u64::MAX` 纳秒（约 584 年）时照原样覆盖，不静默
/// 截到 `u64::MAX` 纳秒。归约偏差上界 `d / 2^128`（每值概率偏移，远低于
/// 非密码学抖动的可达分辨率——显式采纳模归约，不做拒绝采样）。
///
/// ```
/// use std::time::Duration;
/// use std_ext::retry::full_jitter;
///
/// let d = Duration::from_millis(100);
/// let j = full_jitter(d);
/// assert!(j < d, "full jitter 恒在 [0, d) 半开区间内");
/// assert_eq!(full_jitter(Duration::ZERO), Duration::ZERO);
/// ```
#[must_use]
pub fn full_jitter(d: Duration) -> Duration {
    let nanos = d.as_nanos();
    if nanos == 0 {
        return Duration::ZERO;
    }
    // 128 位随机面：两个独立种子 hasher 拼成 u128，覆盖 nanos 的完整值域。
    let hi = u128::from(RandomState::new().build_hasher().finish());
    let lo = u128::from(RandomState::new().build_hasher().finish());
    duration_from_nanos(((hi << 64) | lo) % nanos)
}

/// `u128` 纳秒 → `Duration`（[`full_jitter`] 采样落地）：秒/纳秒两段拆分。
/// 秒段饱和不可达——入参恒 `< d.as_nanos()` 且 `d` 是 `Duration`，秒数必在 `u64` 内。
fn duration_from_nanos(n: u128) -> Duration {
    const NANOS_PER_SEC: u128 = 1_000_000_000;
    Duration::new(
        u64::try_from(n / NANOS_PER_SEC).unwrap_or(u64::MAX),
        (n % NANOS_PER_SEC) as u32, // < 1e9，u32 恒不截断
    )
}

// ── 遥测数值转换（issue#149）──
//
// `Duration::as_millis`/`as_nanos` 是 `u128`：直接 `as u64` 对 `Duration::MAX`
// 量级会回绕成小值（遥测里看起来像「零延迟」）。统一经 `try_from` 饱和到
// `u64::MAX`——不回绕、不改单位；单位由函数名钉死。
#[cfg(feature = "log-embed")]
pub(crate) fn telemetry_ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// 同上，单位纳秒。
#[cfg(feature = "log-embed")]
pub(crate) fn telemetry_ns(d: Duration) -> u64 {
    u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)
}

/// 重试政策：次数/退避/预算三闸，构造期定死、运行期只读（`Copy`）。
///
/// 第 N 次失败后（且裁决放行）睡 `jitter([`backoff_delay`]`(N, base,
/// max_delay)`))`：线性退避饱和截平，再经政策内抖动源映射（默认
/// [`full_jitter`]，内建禁关；[`with_jitter`][RetryPolicy::with_jitter]
/// 注入恒等源=确定性回放）。`base > max_delay` 合法：退避值静默截平到
/// `max_delay`（`backoff_delay` 的 saturating 语义，无害）。
#[derive(Debug, Clone, Copy)]
pub struct RetryPolicy {
    max_attempts: u32,
    base: Duration,
    max_delay: Duration,
    budget: Option<Duration>,
    jitter: JitterFn,
}

impl RetryPolicy {
    /// 新政策：最多 `max_attempts` 次执行（**含首试**——首试不是重试）。
    ///
    /// # Panics
    ///
    /// - `max_attempts == 0`：零次执行不是重试语义，静默通过=调用方以为试过；
    /// - `base` 为零：零退避=忙等风暴；
    /// - `max_delay` 为零：上限为零会把每次退避（含 `base` 非零时）压成零
    ///   ——与零 `base` 同一种忙等风暴，仅换了个参数名表达（issue#114/#147）。
    ///
    /// 构造期 fail-closed（测试写错了就炸，不静默）。`base > max_delay` 仍
    /// 合法（非零上限下饱和截平，见 `backoff_delay`）；要「立即重试」请显式
    /// 不睡眠（不配预算、调用方自己的循环），不要用零上限冒充政策。
    #[must_use]
    pub fn new(max_attempts: u32, base: Duration, max_delay: Duration) -> Self {
        assert!(
            max_attempts >= 1,
            "max_attempts 必须 ≥ 1（首试非重试；零次执行请勿调用 retry）"
        );
        assert!(
            !base.is_zero(),
            "退避 base 必须非零（零退避=忙等风暴，fail-closed 拒绝）"
        );
        assert!(
            !max_delay.is_zero(),
            "退避 max_delay 必须非零（零上限把每次重试延迟压成 0=忙等风暴，fail-closed 拒绝）"
        );
        Self {
            max_attempts,
            base,
            max_delay,
            budget: None,
            jitter: full_jitter,
        }
    }

    /// 总预算闸：op **恒不在** `budget` deadline 之后开跑（issue#251/#304）。
    ///
    /// 两道闸：每次退避睡眠**之前**做投影（issue#251）——已超预算立即停；
    /// 未超但「已耗时 + 即将睡眠」会越过预算 ⇒ 同样停，不白睡一觉。睡醒
    /// 之后、下一次 op 开跑**之前**实测复检（issue#304）——睡眠口只保证足额
    /// 等待、允许 oversleep，遥测阻塞同样计入；已越线即停，绝不带着过期
    /// 预算再跑一轮（[`RetryError::OutOfBudget`]；`elapsed` = 停判时刻的实测
    /// 累计耗时，允许大于 `budget`——oversleep 本身即停因）。
    ///
    /// `budget = 0` 合法且语义明确 = 失败即停（文档化退化形，不是错误）。
    ///
    /// # 红线
    ///
    /// **只配次数不配预算 = 风暴面**：次数闸只封单次调用的重试上界，预算
    /// 闸才封长尾挂死（退避被上层 timeout 提前打断时次数闸形同虚设）——
    /// 生产政策两者都配（backoff crate 的 max_elapsed_time 与次数闸并存即
    /// 双闸先例），先到先停。
    #[must_use]
    pub fn with_budget(mut self, budget: Duration) -> Self {
        self.budget = Some(budget);
        self
    }

    /// 注入抖动源（默认 [`full_jitter`]，无「关闭」开关——注入恒等源
    /// `|d| d` 即确定性回放，供 MockClock 测试口径使用）。
    ///
    /// # 自定义输出的边界
    ///
    /// 管线次序固定：退避值先经 [`backoff_delay`] 按 `max_delay` 饱和截平，
    /// **再**进抖动源——`max_delay` 截断发生在 jitter **之前**而非之后
    /// （issue#335 G28 重裁问句的现状契约）。jitter 输出**不二次截平**：原样
    /// 成为预算投影与实际睡眠的入参，自定义源可返回超过 `max_delay` 的
    /// 膨胀值（行为锚：`b2_g28_retry_usercode` 现状测试）。膨胀值仍受预算闸
    /// 约束——投影越线即睡前停（[`RetryError::OutOfBudget`]）；未配预算则
    /// 按输出全额睡眠。
    #[must_use]
    pub fn with_jitter(mut self, jitter: JitterFn) -> Self {
        self.jitter = jitter;
        self
    }
}

/// 耗尽回灌标准形（backoff.rs 预告）：终未成功时次数与末次错误原样在手。
///
/// [`RetryError::Exhausted`] 覆盖「政策决定不再重试」两因——次数到顶
/// （`attempts == max_attempts`）与判定器拒绝（`attempts` = 拒绝时的执行
/// 次数）；两者调用方处置相同（上抛 last），attempts 字段自带区分。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RetryError<E> {
    /// 次数到顶或判定器拒绝：`attempts` = 实际执行次数，`last` = 末次错误。
    Exhausted {
        /// 实际执行次数。
        attempts: u32,
        /// 末次错误原样回灌（禁包装吞类型）。
        last: E,
    },
    /// 预算闸命中（未到次数上限；睡前投影或醒后复检，issue#251/#304）：
    /// `elapsed` 为停判时刻实测累计耗时。
    OutOfBudget {
        /// 实际执行次数。
        attempts: u32,
        /// 末次错误原样回灌。
        last: E,
        /// 停判时刻的实测累计耗时（可大于 `budget`：oversleep 即停因）。
        elapsed: Duration,
    },
}

impl<E> RetryError<E> {
    /// 取出末次错误（最常见的上抛形状）。
    #[must_use]
    pub fn into_last(self) -> E {
        match self {
            Self::Exhausted { last, .. } | Self::OutOfBudget { last, .. } => last,
        }
    }
}

impl<E: fmt::Display> fmt::Display for RetryError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exhausted { attempts, last } => {
                write!(f, "retry exhausted after {attempts} attempt(s): {last}")
            }
            Self::OutOfBudget {
                attempts,
                last,
                elapsed,
            } => write!(
                f,
                "retry budget exhausted after {attempts} attempt(s), elapsed {}: {last}",
                format_duration(*elapsed)
            ),
        }
    }
}

impl<E: fmt::Debug + fmt::Display> std::error::Error for RetryError<E> {}

/// 同步重试（默认全可重试）：按政策执行 `op` 至成功或闸停。
///
/// 按错误类分流用 [`retry_if`]。op panic 原样传播（不转 Err、不计次）。
///
/// # 红线
///
/// retry **默认假定 op 幂等**：非幂等操作必须自备显式 ack 路径（如
/// idempotency key 重签）再交给 retry，否则重试=双扣/双写。
///
/// # Examples
///
/// MockClock 确定性时间线：两次失败后成功，退避 100+200ms 全经虚拟推进，
/// 零真实 sleep，逐毫秒可断言（真实 `thread::sleep` 不推进虚拟钟，此断言
/// 即 sleep 通路的证伪器）。断言逐毫秒确定值须注入恒等抖动源（默认
/// [`full_jitter`] 会把实际睡眠摊进 `[0, d)`）：
///
/// ```
/// use std::time::Duration;
/// use skeleton::clock::MockClock;
/// use std_ext::retry::{retry, RetryPolicy};
///
/// let clock = MockClock::new();
/// let policy = RetryPolicy::new(3, Duration::from_millis(100), Duration::from_secs(10))
///     .with_jitter(|d| d);
/// let mut remaining = 2u32;
/// let op = || {
///     if remaining > 0 {
///         remaining -= 1;
///         Err("transient")
///     } else {
///         Ok(7u32)
///     }
/// };
/// assert_eq!(retry(op, &policy, &clock).unwrap(), 7);
/// assert_eq!(clock.unix_offset(), Duration::from_millis(300)); // delay(1)+delay(2)
/// ```
pub fn retry<T, E, F, S>(op: F, policy: &RetryPolicy, sleeper: &S) -> Result<T, RetryError<E>>
where
    F: FnMut() -> Result<T, E>,
    S: Sleeper,
{
    retry_if(op, policy, sleeper, |_| true)
}

/// 同步重试（判定器分流）：`retryable(&err)` 为 false 的错误立即停
/// （快路径：零睡眠，[`RetryError::Exhausted`] 记拒绝时执行次数）。
///
/// 幂等假定与抖动语义同 [`retry`]（默认 [`full_jitter`]，判定放行的重试
/// 才会睡眠）。
///
/// # Examples
///
/// ```
/// use std::time::Duration;
/// use skeleton::clock::MockClock;
/// use std_ext::retry::{retry_if, RetryError, RetryPolicy};
///
/// let clock = MockClock::new();
/// let policy = RetryPolicy::new(5, Duration::from_millis(10), Duration::from_secs(1));
/// let op = || Err::<u32, &str>("fatal");
/// let res = retry_if(op, &policy, &clock, |e: &&str| *e == "transient");
/// assert!(matches!(res, Err(RetryError::Exhausted { attempts: 1, .. })));
/// assert_eq!(clock.unix_offset(), Duration::ZERO); // 判定器拒绝：零睡眠立停
/// ```
pub fn retry_if<T, E, F, P, S>(
    mut op: F,
    policy: &RetryPolicy,
    sleeper: &S,
    mut retryable: P,
) -> Result<T, RetryError<E>>
where
    F: FnMut() -> Result<T, E>,
    P: FnMut(&E) -> bool,
    S: Sleeper,
{
    let start = sleeper.now_instant();
    let mut attempts = 0u32;
    loop {
        attempts += 1;
        // 必需动作先落：op 先于任何诊断——订阅者失败或阻塞不得阻止一次尝试，也
        // 不得让「尝试开始」事件成为 op 的前置条件（issue#204）。
        let outcome = op();
        embed_event!(debug, target: "skeleton::retry::attempt", attempt = attempts);
        match outcome {
            Ok(v) => return Ok(v),
            Err(e) => {
                // 裁决序：次数 → 可重试 → 预算；睡前裁决，不为不会发生的重试等待。
                // 每条停判都先把 typed 错误成形，再发事件：诊断失败不得顶替返回值。
                if attempts >= policy.max_attempts {
                    let err = RetryError::Exhausted { attempts, last: e };
                    embed_event!(info, target: "skeleton::retry::verdict", attempt = attempts, decision = "stop_max_attempts");
                    return Err(err);
                }
                if !retryable(&e) {
                    let err = RetryError::Exhausted { attempts, last: e };
                    embed_event!(info, target: "skeleton::retry::verdict", attempt = attempts, decision = "stop_non_retryable");
                    return Err(err);
                }
                let delay = backoff_delay(attempts, policy.base, policy.max_delay);
                // 抖动只采样一次：预算投影与实际睡眠必须同值（full_jitter 每次采样
                // 不同，采样两次会把「投影未越线」与「实际睡过头」错开）。
                let sleep_for = (policy.jitter)(delay);
                // 预算闸（#251：重试永不越过 deadline）：已超预算立即停；未超但
                // 「已耗时 + 即将睡眠」会越过预算 ⇒ 同样停——不白睡一觉，也绝不让
                // op 在预算 deadline 之后开跑（旧实现会睡过线再跑一轮）。
                if let Some(budget) = policy.budget {
                    let elapsed = sleeper
                        .now_instant()
                        .checked_duration_since(start)
                        .expect("单调钟上 start 恒不晚于 now（Sleeper: Clock 契约）");
                    let stop = match elapsed.checked_add(sleep_for) {
                        // 溢出 = 必然越线（fail-closed 侧：停）。
                        None => true,
                        Some(projected) => projected >= budget,
                    };
                    if stop {
                        let err = RetryError::OutOfBudget {
                            attempts,
                            last: e,
                            elapsed,
                        };
                        embed_event!(info, target: "skeleton::retry::verdict", attempt = attempts, decision = "stop_out_of_budget", elapsed_ms = telemetry_ms(elapsed));
                        return Err(err);
                    }
                }
                // 退避睡眠先落（调度好的重试不因遥测失败/阻塞被跳过），诊断在其后：
                // 遥测耗时落在睡眠之外，不被当作退避等待（issue#204）。
                sleeper.sleep(sleep_for);
                // 原 `skeleton::backoff` 的计算入参事件在这里补齐（issue#202：纯算术件不发事件，
                // 观测面移到调用点；base/max/backoff 三者同处一条事件）。
                embed_event!(warn, target: "skeleton::retry::verdict", attempt = attempts, decision = "retry", base_ms = telemetry_ms(policy.base), max_ms = telemetry_ms(policy.max_delay), backoff_ms = telemetry_ms(delay));
                // 截平（base 线性值 > max）才发：saturating 语义下的静默截平
                // 是异常路径留痕点（契约「base>cap 截平发生」）。
                #[cfg(feature = "log-embed")]
                if policy.base.saturating_mul(attempts) > delay {
                    embed_event!(warn, target: "skeleton::retry::backoff", attempt = attempts, linear_ms = telemetry_ms(policy.base.saturating_mul(attempts)), capped_ms = telemetry_ms(delay));
                }
                // 醒后闸（issue#304）：睡眠口只保证足额等待、允许 oversleep，
                // 投影合格不代表醒来仍在预算内。下一次 op 开跑前实测复检，
                // 已越线即停——绝不带着过期预算再跑一轮。放在事件之后：
                // 订阅者阻塞拖过线的时间同样要被本闸捕获。
                if let Some(budget) = policy.budget {
                    let elapsed = sleeper
                        .now_instant()
                        .checked_duration_since(start)
                        .expect("单调钟上 start 恒不晚于 now（Sleeper: Clock 契约）");
                    if elapsed >= budget {
                        let err = RetryError::OutOfBudget {
                            attempts,
                            last: e,
                            elapsed,
                        };
                        embed_event!(info, target: "skeleton::retry::verdict", attempt = attempts, decision = "stop_out_of_budget", elapsed_ms = telemetry_ms(elapsed));
                        return Err(err);
                    }
                }
            }
        }
    }
}

/// 异步睡眠口：退避等待唯一通道（issue#1-2）。**零三方，不留 tokio**——
/// 运行时定时器由调用方对接（如 tokio 门内包一层 `tokio::time::sleep`）。
///
/// 契约：返回的 future 必须**真异步挂起**（轮询驱动型阻塞实现会拖死执行
/// 器且破坏取消安全，禁）；实现禁静默缩短时长（欠睡=退避语义失真）。
pub trait AsyncSleeper {
    /// 异步足额等待 `d`。
    fn sleep(&self, d: Duration) -> impl Future<Output = ()> + Send;
}

/// 异步重试（默认全可重试）：语义与同步 [`retry`] **逐字同**——同一
/// [`RetryPolicy`]、同一裁决序（次数 → 可重试 → 预算）、同一退避映射
/// （含默认 [`full_jitter`]）、同一耗尽回灌 [`RetryError`] 形（into_last
/// 在手）。op panic 同样原样传播（不转 Err、不计次）。
///
/// 与同步面的三处差异，各自有因：
///
/// - **op 收 attempt 序号**（`FnMut(u32)`，自 1 起=首试）：重试侧可按轮次
///   换凭据（如 idempotency key 重签——幂等红线同 [`retry`]，非幂等操作
///   必须自备显式 ack 路径）；
/// - **取消安全**：退避 sleep 内联 await 在本函数返回的 future 里——外层
///   future drop 即全停（在途 sleep future 连带 drop，之后不再睡眠不再
///   重试），无 spawn 逃逸；
/// - **预算闸读真实墙钟**（`std::time::Instant`）：[`AsyncSleeper`] 契约只
///   注入睡眠不含读钟，预算口径=真实耗时（同步面的注入钟口径此处不可达；
///   预算红线同 [`RetryPolicy::with_budget`]：只配次数不配预算=风暴面）。
///
/// # Examples
///
/// ```no_run
/// use std::future::{ready, Future};
/// use std::time::Duration;
/// use std_ext::retry::{retry_async, AsyncSleeper, RetryPolicy};
///
/// // 零依赖演示面：即刻就绪的睡眠口（真实运行时请对接其定时器）。
/// struct ReadySleeper;
/// impl AsyncSleeper for ReadySleeper {
///     fn sleep(&self, _d: Duration) -> impl Future<Output = ()> + Send {
///         ready(())
///     }
/// }
///
/// # async fn demo() {
/// let policy = RetryPolicy::new(3, Duration::from_millis(100), Duration::from_secs(10));
/// let mut remaining = 2u32;
/// let op = |attempt: u32| {
///     let _ = attempt; // 首试=1；可按轮次换凭据
///     let done = remaining == 0;
///     if !done { remaining -= 1; }
///     async move { if done { Ok(7u32) } else { Err("transient") } }
/// };
/// let v = retry_async(&policy, op, ReadySleeper).await.unwrap();
/// assert_eq!(v, 7);
/// # }
/// ```
pub async fn retry_async<F, Fut, T, E, S>(
    policy: &RetryPolicy,
    op: F,
    sleep: S,
) -> Result<T, RetryError<E>>
where
    F: FnMut(u32) -> Fut,
    Fut: Future<Output = Result<T, E>>,
    S: AsyncSleeper,
{
    retry_if_async(policy, op, sleep, |_| true).await
}

/// 异步重试（判定器分流）：`retryable(&err)` 为 false 的错误立即停（快路径：
/// 零睡眠）。语义与同步 [`retry_if`] 逐字同；差异面（attempt 序号/取消安全/
/// 预算口径）见 [`retry_async`]。
///
/// # Examples
///
/// ```no_run
/// use std::future::{ready, Future};
/// use std::time::Duration;
/// use std_ext::retry::{retry_if_async, AsyncSleeper, RetryError, RetryPolicy};
///
/// struct ReadySleeper;
/// impl AsyncSleeper for ReadySleeper {
///     fn sleep(&self, _d: Duration) -> impl Future<Output = ()> + Send {
///         ready(())
///     }
/// }
///
/// # async fn demo() {
/// let policy = RetryPolicy::new(5, Duration::from_millis(10), Duration::from_secs(1));
/// let op = |_| async { Err::<u32, &str>("fatal") };
/// let res = retry_if_async(&policy, op, ReadySleeper, |e: &&str| *e == "transient").await;
/// assert!(matches!(res, Err(RetryError::Exhausted { attempts: 1, .. })));
/// # }
/// ```
pub async fn retry_if_async<F, Fut, T, E, P, S>(
    policy: &RetryPolicy,
    mut op: F,
    sleep: S,
    mut retryable: P,
) -> Result<T, RetryError<E>>
where
    F: FnMut(u32) -> Fut,
    Fut: Future<Output = Result<T, E>>,
    P: FnMut(&E) -> bool,
    S: AsyncSleeper,
{
    let start = Instant::now();
    let mut attempts = 0u32;
    loop {
        attempts += 1;
        // 必需动作先落（同同步面）：op 先于任何诊断，且 op 的 await 在事件之前
        // ⇒ 订阅者失败/阻塞不得阻止一次尝试（issue#204）。
        let outcome = op(attempts).await;
        embed_event!(debug, target: "skeleton::retry::attempt", attempt = attempts);
        match outcome {
            Ok(v) => return Ok(v),
            Err(e) => {
                // 裁决序与同步面逐字同：次数 → 可重试 → 预算；睡前裁决。
                // 停判先把 typed 错误成形，再发事件（诊断失败不得顶替返回值）。
                if attempts >= policy.max_attempts {
                    let err = RetryError::Exhausted { attempts, last: e };
                    embed_event!(info, target: "skeleton::retry::verdict", attempt = attempts, decision = "stop_max_attempts");
                    return Err(err);
                }
                if !retryable(&e) {
                    let err = RetryError::Exhausted { attempts, last: e };
                    embed_event!(info, target: "skeleton::retry::verdict", attempt = attempts, decision = "stop_non_retryable");
                    return Err(err);
                }
                let delay = backoff_delay(attempts, policy.base, policy.max_delay);
                // 抖动只采样一次：预算投影与实际睡眠必须同值（full_jitter 每次采样
                // 不同，采样两次会把「投影未越线」与「实际睡过头」错开）。
                let sleep_for = (policy.jitter)(delay);
                // 预算闸（#251：重试永不越过 deadline，与同步面逐字同）：已超预算
                // 立即停；未超但「已耗时 + 即将睡眠」会越过预算 ⇒ 同样停——不白
                // await 一觉，也绝不让 op 在预算 deadline 之后开跑。
                if let Some(budget) = policy.budget {
                    let elapsed = Instant::now()
                        .checked_duration_since(start)
                        .expect("单调钟上 start 恒不晚于 now（std Instant 单调契约）");
                    let stop = match elapsed.checked_add(sleep_for) {
                        // 溢出 = 必然越线（fail-closed 侧：停）。
                        None => true,
                        Some(projected) => projected >= budget,
                    };
                    if stop {
                        let err = RetryError::OutOfBudget {
                            attempts,
                            last: e,
                            elapsed,
                        };
                        embed_event!(info, target: "skeleton::retry::verdict", attempt = attempts, decision = "stop_out_of_budget", elapsed_ms = telemetry_ms(elapsed));
                        return Err(err);
                    }
                }
                // 取消安全锚点：sleep 内联 await，不 spawn 不装箱——外层
                // future drop 即连带 drop 在途 sleep future，全停。
                // 睡眠先于诊断：调度好的重试不因遥测失败/阻塞被跳过（issue#204）。
                sleep.sleep(sleep_for).await;
                // 原 `skeleton::backoff` 的计算入参事件在这里补齐（issue#202：纯算术件不发事件，
                // 观测面移到调用点；base/max/backoff 三者同处一条事件）。
                embed_event!(warn, target: "skeleton::retry::verdict", attempt = attempts, decision = "retry", base_ms = telemetry_ms(policy.base), max_ms = telemetry_ms(policy.max_delay), backoff_ms = telemetry_ms(delay));
                // 截平（base 线性值 > max）才发：与同步面同口径（抖动前值）。
                #[cfg(feature = "log-embed")]
                if policy.base.saturating_mul(attempts) > delay {
                    embed_event!(warn, target: "skeleton::retry::backoff", attempt = attempts, linear_ms = telemetry_ms(policy.base.saturating_mul(attempts)), capped_ms = telemetry_ms(delay));
                }
                // 醒后闸（issue#304，与同步面同型）：AsyncSleeper 只注入睡眠、
                // 预算读真实墙钟——定时器/执行器/遥测阻塞都可能越过 deadline。
                // 下一次 op 开跑前实测复检，已越线即停，绝不带着过期预算再跑。
                if let Some(budget) = policy.budget {
                    let elapsed = Instant::now()
                        .checked_duration_since(start)
                        .expect("单调钟上 start 恒不晚于 now（std Instant 单调契约）");
                    if elapsed >= budget {
                        let err = RetryError::OutOfBudget {
                            attempts,
                            last: e,
                            elapsed,
                        };
                        embed_event!(info, target: "skeleton::retry::verdict", attempt = attempts, decision = "stop_out_of_budget", elapsed_ms = telemetry_ms(elapsed));
                        return Err(err);
                    }
                }
            }
        }
    }
}
