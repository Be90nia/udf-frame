//! UUIDv7 确定性变体：时间有序 id 生成（RFC 9562 §5.7 布局逐位对表）。
//!
//! 主体常驻零依赖：纯 std，无 feature 门；唯一例外是 `random` 门后的凭据
//! 级 `RandomId`（UUIDv4，getrandom 底座，默认关=不进树，见文件尾段）。
//! 时间面复用 [`skeleton::clock`] 挂钟面
//!（`now_system` → 48bit `unix_ts_ms`），机器指纹由采用方注入（推荐
//! [`crate::hash::stable64`] 派生，本域不绑定派生方式）。
//!
//! # 布局（RFC 9562 §5.7，128bit 大端）
//!
//! ```text
//! 48bit unix_ts_ms | 4bit ver=0111 | 12bit rand_a | 2bit var=10 | 62bit rand_b
//! ```
//!
//! 确定性变体映射（拍板）：rand_a = 同毫秒单调 counter（基址=指纹固定派
//! 生），rand_b = 机器指纹低 62 位。随机 id 破坏确定性测试与回放——本域
//! 契约：**同指纹 + 同钟时间线 + 同调用序 → 逐位同 id 序列**。
//!
//! # 排序保证（契约声明）
//!
//! - 同指纹（全部句柄）：[`IdGen::gen`] 数值**严格递增**（线性化点=锁内
//!   装配）；同毫秒支出上限 = 4096 − 基址（初值毫秒差 1：GenState 初始
//!   `last_ms=0` 与挂钟 ms=0 重合，首调走同毫秒臂、首枚=基址+1，该毫秒
//!   配额 4095 − 基址；基址=0xFFF 时初值毫秒首调即配额 panic）；
//! - 跨指纹：毫秒级时间序（48bit 时间戳），同毫秒内无全局序；
//! - 时钟回拨：停走不倒退（时间戳复用 `last_ms`，counter 前进保序）。
//!
//! # 姿态（骨架哲学 fail-closed/显式/禁静默；拍板点）
//!
//! - **同毫秒配额耗尽 = fail-closed panic**（拍板点）：12bit counter 上限
//!   4096/ms。生态先例（uuid7 crate V7Generator / ulid monotonic）选择
//!   「等待下一毫秒」——本域拒绝：等待与 MockClock 冻结语义/零自旋纪律冲
//!   突（冻结钟上等待=活锁），且 `gen()` 无错误通道；持续率超 4M id/s 的
//!   采用方应分片指纹；
//! - **counter 基址 = 指纹固定派生**（拍板点）：生态为防 id 预测取随机基
//!   址；确定性变体反其道——`base = 指纹 >> 13 & 0xFFF` 纯函数，回放可复
//!   现优先于不可预测性（id 非机密值面）；
//! - **同指纹单权威注册表**（拍板点）：进程级注册表按指纹共享状态，同指纹
//!   [`IdGen::new`] 复用同一权威——跨句柄严格递增、零撞 id（生态文档明示多
//!   生成器同域可能撞 id，ulid monotonic；本域把该失败类结构上消灭）。注册
//!   表项进程内常驻、**永不淘汰**（淘汰 = 重置 counter = 重发 id，破严格单调
//!   /零撞契约）⇒ 指纹必须来自**有界且可信的域集**（机器/部署/分片），不得
//!   逐请求/逐租户派生；注册表 population 可读（[`process_registry`]），宿主
//!   据此发现意外域增长。动态域/多租户自持 [`IdRegistry::bounded`]：超限是
//!   预期的 [`RegistryFull`] 准入失败，不是静默内存增长。后建句柄的 clock 参
//!   数只作本句柄读取面，权威状态由实际 gen 序列喂养，停走 armor 兜任意钟错乱；
//! - **指纹取低 62 位**（拍板点）：高 2 位被 var 位占用，全部输出位（时间
//!   戳/counter/rand_b）只依赖低 62 位——注册表准入按 `fp & MASK62` 归一为
//!   **有效 namespace**（gh-299）：仅高 2 位互异的指纹共享同一权威，不会
//!   产出逐位相同的重复序列（population/limit 同口径计数）。
//!
//! # 坑面 armor（每坑一测，见 `tests/id.rs`；坑面对表 uuid7 crate
//! V7Generator 与 ulid 3.0 monotonic）
//!
//! | 坑 | 来源 | 堵法 | 测试名 |
//! |---|---|---|---|
//! | 同毫秒 12bit 配额（4096）耗尽：静默借位或等待活锁 | uuid7 V7Generator（等待下一 ms） | fail-closed 带因 panic | `counter_overflow_fails_closed` |
//! | 挂钟回拨（NTP）破序 | clock armor：SystemTime 非单调 | 停走不倒退：now<last 复用 last_ms | `clock_rollback_stalls_without_regression` |
//! | counter 初值随机基址破坏确定性回放 | uuid7/ulid 防预测随机基址 | 基址=指纹派生（固定纯函数） | `deterministic_replay_same_timeline_same_sequence` |
//! | 同指纹多实例独立 counter 同毫秒撞 id | ulid monotonic 文档明示的多生成器风险 | 进程级单权威注册表 | `same_fingerprint_handles_share_authority` |
//! | 版本/变体位写错（自造变体） | RFC 9562 §5.7 ver=0111/var=10 | 位面常量集中装配 + 布局逐位测试 | `layout_matches_rfc9562` |
//! | u128 序列化端序漂移 | RFC 9562 §5.1 大端布局 | `{:032x}` 即大端 hex，标准连字形 | `string_form_is_rfc_hyphenated` |
//! | 48bit 时间戳静默回绕（≈公元 10889 年） | RFC 9562 字段宽即上限 | 越界 fail-closed panic | `ts_overflow_fails_closed` |
//! | epoch 前挂钟 | SystemTime 可表示 1970 前 | `duration_since` 显式 Err → fail-closed | `pre_epoch_clock_fails_closed` |
//! | 有效 namespace alias（仅高 2 位互异指纹）：两份 GenState 同时间线产出逐位相同序列 | gh-299 | 注册表按低 62 位有效 namespace 归一准入 | `alias_fingerprints_share_authority_by_valid_namespace` |
//!
//! # Examples
//!
//! MockClock 确定性时间线：同毫秒单调、跨毫秒时间序、标准连字形式。
//!
//! ```
//! use std::time::Duration;
//! use std::sync::Arc;
//!
//! use skeleton::clock::MockClock;
//! use std_ext::id::IdGen;
//!
//! let clock = Arc::new(MockClock::new());
//! clock.advance(Duration::from_millis(1));
//! let gen = IdGen::new(0xC0FFEE, clock.clone());
//!
//! let a = gen.gen();
//! let b = gen.gen();
//! assert!(b > a, "同毫秒：counter 前进，严格递增");
//!
//! clock.advance(Duration::from_millis(1));
//! let c = gen.gen();
//! assert!(c > b, "跨毫秒：时间序");
//!
//! assert_eq!((a.as_u128() >> 76) & 0xF, 7, "RFC 9562 version 7");
//! let s = a.to_string();
//! assert_eq!(s.len(), 36, "8-4-4-4-12 标准连字形：{s}");
//! ```
//!
//! # 性能锚（2026-10-17，release/std Instant 粗测，详见
//! id 域性能锚（本地留存，未入库）；复跑载体 examples/id_multidim.rs）
//!
//! - `gen()` 恒零分配（[`Id`] 值面 Copy 无堆；counting allocator 净活断言
//!   ==0）；
//! - 非竞争 `gen()`：SystemClock 端到端 ~37ns（now_system 直通 ~16ns，净
//!   算术+权威锁 ~21ns 差值口径）；MockClock 臂（替身钟锁+权威锁双锁）
//!   ~34-44ns（跨轮方差）；
//! - 批量梯度 100/1k/10k（冻结钟 counter 面）~34-58ns/id（跨机粗测噪声带，1k 点可达 ~58），无系统性规模效应；
//! - `to_string()`（[`Display`](std::fmt::Display) 字符串面）~590ns（两次
//!   分配即用即弃净零，展示面非热路径）；
//! - 延迟分布（per-call Instant 计时含钟开销双担，绝对值偏高看形态）：
//!   p50/p99 ~100ns，p99.9 ~200-400ns；
//! - 竞争单点（冻结钟 4000 ids，粗测含线程 spawn 摊销，仅定性）：1 线程
//!   ~86ns/id vs 2 线程 ~90ns/id 无悬崖——单 Mutex 权威竞争面在锁域不在
//!   此域（契约明示）；
//! - ④⑦ 收窄：无运行时调参面 / 单权威 cell（非热点计数阵列）。
//!
//! log-embed：无埋点决策点——`gen` 无拒绝/等待路径（配额耗尽=fail-closed
//! panic），装配是纯计算（埋点纪律：禁埋纯计算路径）。

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::UNIX_EPOCH;

use skeleton::clock::Clock;

/// 48bit 时间戳字段上界（RFC 9562 §5.7 字段宽即上限）。
const TS_MAX: u64 = (1 << 48) - 1;
/// 12bit 同毫秒 counter 上限（rand_a 字段宽）。
const COUNTER_MAX: u16 = (1 << 12) - 1;
/// 62bit rand_b 掩码（高 2 位为 var 位）。
const MASK62: u64 = (1 << 62) - 1;

/// 时间有序 id 值类型（UUIDv7 确定性变体）：数值面（`u128`）承载排序与
/// 持久化往返（[`Id::as_u128`]/[`Id::from_u128`]），字符串面 = RFC 9562
/// §5.1 标准连字形（[`std::fmt::Display`] 出 / [`std::str::FromStr`] 入，
/// hex 位大小写不敏感）。值语义（`Copy`），比较/散列按数值面全序。
///
/// # Examples
///
/// ```
/// use std_ext::id::Id;
///
/// // 版本/变体 nibble 落位由布局保证（14 位='7'，19 位∈8..b）。
/// let id = Id::from_u128((7u128 << 76) | (0b10u128 << 62));
/// let s = id.to_string();
/// assert_eq!(&s[14..15], "7");
/// assert!(matches!(s.as_bytes()[19], b'8'..=b'b'));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Id(u128);

impl Id {
    /// 数值面（持久化编码/位面诊断用；位布局见模块文档）。
    #[must_use]
    pub const fn as_u128(self) -> u128 {
        self.0
    }

    /// 自数值面装配（回放/跨进程迁移侧用；形状不校验——数值面是透明
    /// 载体，位语义归消费方）。
    #[must_use]
    pub const fn from_u128(value: u128) -> Self {
        Self(value)
    }
}

impl std::fmt::Display for Id {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let hex = format!("{:032x}", self.0);
        write!(
            f,
            "{}-{}-{}-{}-{}",
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..32]
        )
    }
}

/// 连字形解析错误（两态显式，禁静默回退）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdParseError {
    /// 非 8-4-4-4-12 连字形（段数/段长不符）。
    Shape,
    /// hex 位非法。
    Hex,
}

impl std::fmt::Display for IdParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Shape => write!(f, "expected 8-4-4-4-12 hyphenated hex id"),
            Self::Hex => write!(f, "invalid hex digit in id"),
        }
    }
}

impl std::error::Error for IdParseError {}

impl std::str::FromStr for Id {
    type Err = IdParseError;

    /// 解析 RFC 9562 §5.1 标准连字形（hex 位大小写不敏感；段数/段长必须
    /// 逐位对表 8-4-4-4-12，否则 [`IdParseError::Shape`]）。
    ///
    /// # Examples
    ///
    /// ```
    /// use std::str::FromStr;
    ///
    /// use std_ext::id::{Id, IdParseError};
    ///
    /// let id = Id::from_str("00000000-0000-7000-8000-000000c0ffee").unwrap();
    /// assert_eq!(id.as_u128() >> 76, 7);
    /// assert_eq!("abc".parse::<Id>(), Err(IdParseError::Shape));
    /// ```
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let segs = s.split('-').collect::<Vec<_>>();
        let shape_ok = segs.len() == 5
            && segs[0].len() == 8
            && segs[1].len() == 4
            && segs[2].len() == 4
            && segs[3].len() == 4
            && segs[4].len() == 12;
        if !shape_ok {
            return Err(IdParseError::Shape);
        }
        let mut value = 0u128;
        for seg in &segs {
            for c in seg.chars() {
                let digit = c.to_digit(16).ok_or(IdParseError::Hex)?;
                value = (value << 4) | u128::from(digit);
            }
        }
        Ok(Self(value))
    }
}

/// 时间有序 id 生成器（UUIDv7 确定性变体）：同一指纹的全部句柄共享单权威。
///
/// 构造经 [`IdGen::new`]；[`Clone`] 廉价（Arc 句柄），跨线程安全
///（`Send + Sync`）。句柄不可手搓，只能经注册表获得——同指纹撞 id 的失败
/// 类在结构上不存在。
#[derive(Clone)]
pub struct IdGen {
    fingerprint: u64,
    clock: Arc<dyn Clock>,
    state: Arc<Mutex<GenState>>,
}

/// 单权威可变状态：线性化点 = `gen` 锁内装配前一刻。
struct GenState {
    /// 线性化时间戳：停走语义下可滞后于真实钟（回拨 armor）。
    last_ms: u64,
    /// 当前毫秒 counter（rand_a）；新毫秒重置为 `base`。
    counter: u16,
    /// 每毫秒 counter 重置基址 = 指纹固定派生（确定性拍板）。
    base: u16,
}

impl GenState {
    /// 构造态 `last_ms=0/counter=base`：epoch 当毫秒（ms=0，仅 MockClock
    /// 零偏移可达）首个 id 的 counter 为 base+1（无「未用」标记位，语义仍
    /// 单调确定；测试从 ms=1 起步避开）。
    fn new(fingerprint: u64) -> Self {
        let base = base_of(fingerprint);
        Self {
            last_ms: 0,
            counter: base,
            base,
        }
    }
}

/// 指纹注册表（#126）：指纹 → 单权威状态的准入面，可选**有上限**。
///
/// 注册表项**进程内常驻、永不淘汰**：淘汰 = 重置 counter = 重发 id，直接破坏
/// 同指纹严格递增/零撞契约（[`IdGen::gen`]）。所以「有界」只能靠**拒绝新指
/// 纹**（[`RegistryFull`]），不能靠回收旧项。
///
/// 两种用法：
///
/// - **进程级**：[`process_registry`] / [`IdGen::new`]，无上限。指纹必须来自
///   有界且可信的域集（机器/部署/分片），**不得**逐请求/逐租户派生——注册表
///   不淘汰，指纹空间无界即内存无界；
/// - **显式自持**：[`IdRegistry::bounded`] 给动态域/多租户面——指纹空间有硬上
///   界，超限是预期的准入失败而不是静默增长。
///
/// 同指纹跨句柄仍共享同一权威（[`IdRegistry::open`] 复用同一个 `Arc`）：严格
/// 递增与确定性回放语义不变。
pub struct IdRegistry {
    states: Mutex<HashMap<u64, Arc<Mutex<GenState>>>>,
    limit: Option<usize>,
}

impl IdRegistry {
    /// 无上限注册表（条目不淘汰——指纹域集由采用方自身保证有界）。
    pub fn new() -> Self {
        Self {
            states: Mutex::new(HashMap::new()),
            limit: None,
        }
    }

    /// 有上限注册表：最多 `max` 个指纹，新指纹超限返回 [`RegistryFull`]。
    /// 已登记指纹**不受上限影响**（拒绝新指纹，不动既有权威）。
    pub fn bounded(max: usize) -> Self {
        Self {
            states: Mutex::new(HashMap::new()),
            limit: Some(max),
        }
    }

    /// 取/建该指纹的权威句柄（按有效 namespace 归一准入：同指纹及仅高 2 位
    /// 互异的 alias 指纹复用同一权威，跨句柄严格递增、零撞 id）。
    ///
    /// `clock` 只作本句柄读取面，语义同 [`IdGen::new`]。
    pub fn open(&self, fingerprint: u64, clock: Arc<dyn Clock>) -> Result<IdGen, RegistryFull> {
        let state = self.admit(fingerprint)?;
        Ok(IdGen {
            fingerprint,
            clock,
            state,
        })
    }

    /// 已登记指纹数（population 度量：宿主据此发现意外的域增长）。
    #[must_use]
    pub fn len(&self) -> usize {
        self.states
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    /// 空注册表（与 [`IdRegistry::len`] 配对）。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 准入：按**有效 namespace**（`fp & MASK62`，gh-299）归一——时间戳/
    /// counter/rand_b 全部输出位只依赖低 62 位（基址位段 ⊂ 低 62 位、
    /// rand_b 显式掩码），仅高 2 位互异的指纹共享同一权威，杜绝两份
    /// GenState 在同时间线产出逐位相同序列；population/limit 按有效
    /// namespace 计数。同 namespace 命中即复用；新 namespace 受上限约束，
    /// 拒绝时不改任何既有项。
    fn admit(&self, fingerprint: u64) -> Result<Arc<Mutex<GenState>>, RegistryFull> {
        // 有效 namespace：高 2 位从不进入任何输出位（见模块文档「指纹取低
        // 62 位」），按其归一键入，alias 指纹在此合并。
        let namespace = fingerprint & MASK62;
        let mut states = self.states.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(state) = states.get(&namespace) {
            return Ok(state.clone());
        }
        if let Some(limit) = self.limit {
            if states.len() >= limit {
                return Err(RegistryFull { limit });
            }
        }
        let state = Arc::new(Mutex::new(GenState::new(namespace)));
        states.insert(namespace, state.clone());
        Ok(state)
    }
}

impl Default for IdRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// 有界注册表拒绝新 namespace：`limit` = 配置的有效 namespace 数上限
///（拒绝时 `len == limit`；仅高 2 位互异的 alias 指纹不占新名额，gh-299）。
///
/// 唯一失败原因是**指纹空间超限**（见 [`IdRegistry::bounded`]）；已发行 id 的
/// counter 状态禁止重置，故这里没有「淘汰旧指纹再准入」的路径。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegistryFull {
    /// 注册表配置的指纹数上限。
    pub limit: usize,
}

impl std::fmt::Display for RegistryFull {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "id fingerprint registry full ({} fingerprints): new fingerprint rejected \
             (eviction would reset counters and reissue ids); use one bounded registry per \
             trusted domain set or shard fingerprints",
            self.limit
        )
    }
}

impl std::error::Error for RegistryFull {}

/// 进程级注册表（[`IdGen::new`] 的权威面）：population 度量读侧 +
/// 统一准入点。
///
/// 宿主可用 `process_registry().len()` 监控指纹数增长——持续增长即「指纹被
/// 逐请求/逐租户派生」的信号，应改用自持的有界 [`IdRegistry`]（#126）。
pub fn process_registry() -> &'static IdRegistry {
    &REGISTRY
}

/// 进程级指纹注册表：同指纹单权威（撞 id 失败类的结构性消灭）。
static REGISTRY: LazyLock<IdRegistry> = LazyLock::new(IdRegistry::new);

impl IdGen {
    /// 新生成器：同指纹复用进程内既有权威（跨句柄严格递增、零撞 id）。
    ///
    /// `clock` 只作本句柄读取面（推荐 [`skeleton::clock::SystemClock`] 生产 /
    /// [`skeleton::clock::MockClock`] 测试）；权威时间线由实际 gen 序列喂养，
    /// 任意钟错乱被停走 armor 兜住。
    ///
    /// # 指纹信任边界（#126）
    ///
    /// 本构造器走**无上限**的进程级注册表（[`process_registry`]），条目不淘
    /// 汰：指纹必须是**有界且进程内可信**的域集（机器/部署/分片，见
    /// [`crate::hash::stable64`] 派生），**不得**逐请求/逐租户/动态生成——那等于
    /// 无界内存增长。动态域/多租户请自持 [`IdRegistry::bounded`]，把
    /// [`RegistryFull`] 当准入失败处理；宿主可用 `process_registry().len()`
    /// 监控指纹数增长。
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use skeleton::clock::SystemClock;
    /// use std_ext::id::IdGen;
    ///
    /// let gen = IdGen::new(0xBADC0DE, Arc::new(SystemClock));
    /// let id = gen.gen();
    /// assert_eq!((id.as_u128() >> 76) & 0xF, 7);
    /// ```
    #[must_use]
    pub fn new(fingerprint: u64, clock: Arc<dyn Clock>) -> Self {
        let state = process_registry()
            .admit(fingerprint)
            .unwrap_or_else(|e| unreachable!("进程级注册表无上限，准入不会失败：{e}"));
        Self {
            fingerprint,
            clock,
            state,
        }
    }

    /// 生成下一个 id（[`Id`] 值，恒零分配）。
    ///
    /// 排序保证与 fail-closed 语义见模块文档；同毫秒配额（4096−基址）耗尽
    /// 时带因 panic（拒绝静默借位/拒绝等待活锁）。
    #[must_use]
    pub fn gen(&self) -> Id {
        let now_ms = unix_ms(&*self.clock);
        let mut s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if now_ms > s.last_ms {
            // 新毫秒：时间戳前进，counter 重置基址。
            s.last_ms = now_ms;
            s.counter = s.base;
        } else {
            // 同毫秒或挂钟回拨（now_ms <= last_ms）：停走不倒退——时间戳
            // 复用 last_ms，counter 前进保严格递增（回拨 armor）。
            if s.counter == COUNTER_MAX {
                panic!(
                    "id 域同毫秒序列配额耗尽（12bit counter 上限 4096/ms）：fingerprint={:#018x} \
                     停走毫秒 ms={} 已配满——fail-closed 拒绝借位与等待活锁；持续率超 4M id/s 请分片指纹",
                    self.fingerprint, s.last_ms
                );
            }
            s.counter += 1;
        }
        Id(assemble(s.last_ms, s.counter, self.fingerprint))
    }

    /// 本句柄的机器指纹（诊断/分片对账用）。
    #[must_use]
    pub fn fingerprint(&self) -> u64 {
        self.fingerprint
    }
}

impl fmt::Debug for IdGen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IdGen")
            .field("fingerprint", &self.fingerprint)
            .finish_non_exhaustive()
    }
}

/// counter 基址 = 指纹固定派生（确定性拍板；移位 13 打散与 rand_b 低 12
/// 位的平凡相关，纯函数无安全语义）。
fn base_of(fingerprint: u64) -> u16 {
    ((fingerprint >> 13) & 0x0FFF) as u16
}

/// 挂钟毫秒（48bit 字段语义，越界 fail-closed）。
fn unix_ms(clock: &dyn Clock) -> u64 {
    let since_epoch = clock.now_system().duration_since(UNIX_EPOCH).expect(
        "id v7 时间戳要求挂钟在 UNIX_EPOCH 之后（epoch 前无法编码 48bit unix_ts_ms，fail-closed）",
    );
    let ms = u64::try_from(since_epoch.as_millis())
        .expect("unix 毫秒超出 u64 表示（平台钟异常，fail-closed）");
    if ms > TS_MAX {
        panic!(
            "id v7 时间戳超出 48bit unix_ts_ms 字段（RFC 9562 布局上限，约公元 10889 年）：\
             ms={ms}——fail-closed 拒绝静默回绕破序"
        );
    }
    ms
}

/// RFC 9562 §5.7 位面装配（大端；ver=0111/var=10 常量集中在此，禁散落）。
fn assemble(ms: u64, counter: u16, fingerprint: u64) -> u128 {
    (u128::from(ms) << 80)
        | (0x7u128 << 76)
        | (u128::from(counter) << 64)
        | (0b10u128 << 62)
        | u128::from(fingerprint & MASK62)
}

// ── RandomId（UUIDv4 凭据级，`random` feature 门：关=本段整体编译消失）──
//
// 选型分野：v7 [`Id`] = 排序友好事件 id（时间面前缀可推、同指纹严格递增）；
// `RandomId` = 凭据/令牌（不可预测优先，无序无结构）。

/// OS CSPRNG 不可用（[`getrandom::Error`] 直通；两态显式，禁自造「降级成
/// 功」——Netscape/Debian/Android 三事故全是弱熵回退产物）。
#[cfg(feature = "random")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RngError(getrandom::Error);

#[cfg(feature = "random")]
impl fmt::Display for RngError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "os csprng unavailable: {}", self.0)
    }
}

#[cfg(feature = "random")]
impl std::error::Error for RngError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

#[cfg(feature = "random")]
impl From<getrandom::Error> for RngError {
    fn from(e: getrandom::Error) -> Self {
        Self(e)
    }
}

/// 凭据级随机 id（UUIDv4，RFC 9562 §4.2）：除 `ver=0100`/`var=10` 位面外
/// 122 位纯随机（OS CSPRNG 直通），无时间/PID 等任何可推明文面。与时间
/// 有序的 [`Id`]（v7）选型：要排序/事件时间线 → [`Id`]；要不可预测（凭
/// 据、令牌、secret 关联号）→ 本类型。
///
/// # 红线
///
/// - **凭据 id 禁时间/PID 位面**：Netscape SSL（1995）、Debian OpenSSL
///   （2008, CVE-2008-0166）、Android SecureRandom（2013）三事故全是弱熵/
///   可推熵产物——本类型除 ver/var 位面外无任何结构化字段，也没有非随机
///   回退路径；
/// - **失败 fail-closed**：[`RandomId::new`]/[`RandomId::fill_ids`]/[`RandomId::fill_bytes`]
///   直通 OS CSPRNG，填不满即 [`RngError`]，无任何弱熵回退；
/// - **阻塞语义**：early-boot（含 VM 冷启）下 OS 熵池可能未就绪，getrandom
///   恒选阻塞（数秒到一分钟以上）；本域不提供非阻塞选项——怕阻塞就把生
///   成挪到熵就绪之后，禁换弱熵源；
/// - **禁池化**：预生成池+复用 = 熵摊薄，一个池泄漏即全体泄漏；批量需求
///   走 [`RandomId::fill_ids`] 一次取整 buffer（唯一合规性能路径）。
///
/// 字符串面/数值面与 [`Id`] 同形：RFC 9562 §5.1 标准连字形
///（[`std::fmt::Display`] 出 / [`std::str::FromStr`] 入，hex 位大小写不
/// 敏感）+ [`RandomId::as_u128`]/[`RandomId::from_u128`] 数值面往返。值语
/// 义（`Copy`）。
///
/// # Examples
///
/// ```
/// use std::str::FromStr;
///
/// use std_ext::id::RandomId;
///
/// let id = RandomId::new().unwrap();
/// assert_eq!((id.as_u128() >> 76) & 0xF, 4, "ver=0100");
/// assert_eq!((id.as_u128() >> 62) & 0b11, 0b10, "var=10");
/// let s = id.to_string();
/// assert_eq!(s.len(), 36, "8-4-4-4-12 标准连字形：{s}");
/// assert_eq!(RandomId::from_str(&s).unwrap(), id, "字符串面往返");
/// ```
///
/// # 坑面 armor（每坑一测，见 `tests/id.rs` `v4_random` 段；坑面对表调研
/// 报告域 4：外部踩坑调研（本地留存，未入库））
///
/// | 坑 | 堵法 | 测试名 |
/// |---|---|---|
/// | 失败自造弱熵回退（时间戳/PID 兜底） | 只走 OS CSPRNG，Err fail-closed，无 fallback 分支 | `rng_failure_fails_closed_no_fallback`（两态签名钉死）+ 唯一性体量测试反证弱熵 |
/// | id 位面混入时间/PID → 可预测（Netscape 型） | 122 位纯随机，无明文面 | `credential_ids_have_no_guessable_fields` |
/// | ver/var 位面写错/端序漂移 | 位面常量集中装配 + §4.2 逐位对表 | `layout_matches_rfc9562_v4` |
/// | early boot 阻塞语义未声明 | 本节红线（getrandom 恒选阻塞） | 文档红线（无测试，同 v7 表先例） |
/// | 批量 raw 面被误当 id 面（fill 只填 entropy 不装位面，gh-299） | `fill_ids`（id 面，逐块装位面）/`fill_bytes`（raw 面具名）拆分，旧 `fill` 保留兼容 | `fill_ids_sets_v4_planes_on_every_block` + `fill_ids_rejects_len_not_multiple_of_16` + `fill_bytes_keeps_raw_entropy_semantics_no_id_planes` |
///
/// 不采纳：`fast-rng` 类加速（安全面禁换非 CSPRNG 熵源）、池化复用（熵摊
/// 薄）。
#[cfg(feature = "random")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RandomId(u128);

#[cfg(feature = "random")]
impl RandomId {
    /// 生成一枚 v4 随机 id：OS CSPRNG 直通（可能阻塞，见类型红线），失败
    /// 即 [`RngError`]——无任何弱熵回退。
    pub fn new() -> Result<Self, RngError> {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes)?;
        Ok(Self(assemble_v4(bytes)))
    }

    /// raw bytes 批量入口（**旧名保留兼容；gh-299 拆分后新代码用
    /// [`RandomId::fill_ids`]（v4 id 面）/ [`RandomId::fill_bytes`]（raw
    /// 面具名）**）：一次 OS CSPRNG 调用填满 `dest`，字节原样直通，**不设
    /// ver/var 位面**（产出不是合法 v4 id，禁按 id 消费）。`dest` 两态落
    /// 地：`Ok` 全填；`Err` 按 getrandom 契约视为已消费，禁读。
    #[deprecated(
        since = "0.1.0",
        note = "兼容别名（gh-299 拆分）：raw 面用 fill_bytes、v4 id 面用 fill_ids；旧名仅为既有调用保留，不再扩展"
    )]
    pub fn fill(dest: &mut [u8]) -> Result<(), RngError> {
        Self::fill_bytes(dest)
    }

    /// raw entropy 面：一次 OS CSPRNG 调用填满 `dest`，字节原样直通（不设
    /// ver/var 位面——这不是 id 面，按字节流消费）。`dest` 两态落地：`Ok`
    /// 全填；`Err` 按 getrandom 契约视为已消费，禁读。
    pub fn fill_bytes(dest: &mut [u8]) -> Result<(), RngError> {
        Ok(getrandom::fill(dest)?)
    }

    /// 批量 v4 id 面：一次 OS CSPRNG 调用填满 `dest`（N 枚 id = 一次
    /// `16·N` 字节 fill invocation，禁 N 次单枚调用、禁预生成池），逐
    /// 16B 块装配 ver=0100/var=10 位面（其余 122 位 = OS entropy 原样，
    /// 无时间/PID 等可推明文面）。`dest.len()` 必须是 16 的倍数（id 只能
    /// 整枚装配）：违反 = fail-closed panic，先于任何 entropy 请求（`Err`
    /// 通道保留给 OS CSPRNG 失败）。`dest` 两态落地：`Ok` = 全部块为合法
    /// v4 id 连续排布；`Err` 按 getrandom 契约视为已消费（部分写入可能
    /// 残留），禁读任何块。
    pub fn fill_ids(dest: &mut [u8]) -> Result<(), RngError> {
        fill_ids_with(dest, getrandom::fill)
    }

    /// 数值面（持久化编码/位面诊断用；位布局见类型文档）。
    #[must_use]
    pub const fn as_u128(self) -> u128 {
        self.0
    }

    /// 自数值面装配（回放/跨进程迁移侧用；形状不校验——数值面是透明
    /// 载体，位语义归消费方）。
    #[must_use]
    pub const fn from_u128(value: u128) -> Self {
        Self(value)
    }
}

#[cfg(feature = "random")]
impl fmt::Display for RandomId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // 字符串面与 Id 同机械（§5.1 连字形与版本位面无关），禁第二份实现。
        fmt::Display::fmt(&Id::from_u128(self.0), f)
    }
}

#[cfg(feature = "random")]
impl std::str::FromStr for RandomId {
    type Err = IdParseError;

    /// 解析 RFC 9562 §5.1 标准连字形（同 [`Id`]：hex 大小写不敏感、段数/
    /// 段长逐位对表 8-4-4-4-12、形状不校验 ver/var 位）。
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        <Id as std::str::FromStr>::from_str(s).map(|id| Self(id.as_u128()))
    }
}

/// RFC 9562 §4.2 位面装配：ver=0100/var=10 常量集中在 [`apply_v4_planes`]
///（禁散落，同 v7 `assemble` 先例）；其余 122 位 = OS CSPRNG 原样，无任何
/// 结构化明文。
#[cfg(feature = "random")]
fn assemble_v4(mut bytes: [u8; 16]) -> u128 {
    apply_v4_planes(&mut bytes);
    u128::from_be_bytes(bytes)
}

/// ver/var 位面写入（RFC 9562 §4.2：byte6 高 nibble=0100、byte8 高两位=
/// 10）：常量唯一落点，单枚装配（[`assemble_v4`]）与批量装配
///（[`fill_ids_with`]）共用，禁散落。
#[cfg(feature = "random")]
fn apply_v4_planes(bytes: &mut [u8; 16]) {
    bytes[6] = (bytes[6] & 0x0F) | 0x40;
    bytes[8] = (bytes[8] & 0x3F) | 0x80;
}

/// 批量 id 装配核心（[`RandomId::fill_ids`] 直通面 + 单测 stub 注入面共
/// 用）：恰一次 `16·N` 字节 entropy 请求，逐块装位面。熵源形状 =
/// `getrandom::fill` 同款签名——红线：禁第二熵源（见 [`RandomId`]）。
#[cfg(feature = "random")]
fn fill_ids_with<F>(dest: &mut [u8], mut fill_entropy: F) -> Result<(), RngError>
where
    F: FnMut(&mut [u8]) -> Result<(), getrandom::Error>,
{
    assert!(
        dest.len().is_multiple_of(16),
        "RandomId::fill_ids 按整枚 v4 id（16B）装配：len={} 不是 16 的倍数，fail-closed",
        dest.len()
    );
    fill_entropy(dest)?;
    for block in dest.chunks_exact_mut(16) {
        apply_v4_planes(block.try_into().expect("chunks_exact_mut 保证 16B 块"));
    }
    Ok(())
}

#[cfg(all(test, feature = "random"))]
mod random_tests {
    use super::*;

    /// gh-299 验收：N 枚 id = 恰一次 `16·N` 字节 entropy invocation + 逐块
    /// 位面装配（计数 stub 源给确定性证据；真实 CSPRNG 面见 `tests/id.rs`
    /// `v4_random` 段）。
    #[test]
    fn fill_ids_consumes_one_16n_invocation_with_planes() {
        let mut requested = Vec::new();
        let mut stub = |dest: &mut [u8]| {
            requested.push(dest.len());
            dest.fill(0xAA);
            Ok::<(), getrandom::Error>(())
        };
        let mut buf = vec![0u8; 3 * 16];
        fill_ids_with(&mut buf, &mut stub).expect("stub 熵源可用");
        assert_eq!(
            requested,
            vec![3 * 16],
            "N 枚 id = 恰一次 16·N 字节请求（禁逐枚 N 次调用）"
        );
        // 位面装配确定性证明：stub 常量 0xAA → byte6=0x4A（ver=0100）；
        // byte8=0xAA 恒等（0xAA 高两位恰为 var=10）。
        for block in buf.chunks_exact(16) {
            assert_eq!(block[6], 0x4A, "ver=0100 覆写 byte6 高 nibble");
            assert_eq!(block[8], 0xAA, "var=10 覆写 byte8 高两位（0xAA 恒等）");
        }

        // len 非 16 倍数 = 先于 entropy 请求 fail-closed（stub 计数不得变化）。
        let mut short = [0u8; 8];
        let mut calls = 0usize;
        let mut probe = |_: &mut [u8]| {
            calls += 1;
            Ok::<(), getrandom::Error>(())
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            fill_ids_with(&mut short, &mut probe)
        }));
        assert!(result.is_err(), "len 非 16 倍数必须 panic");
        assert_eq!(calls, 0, "长度检查先于任何 entropy 请求");
    }
}
