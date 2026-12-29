//! 分层字节预算（ADR 0013 S 变体：静态保底不外借 + 共享弹性竞争）。
//!
//! `TieredByteBudget` 是 `ObjectPool` idle 驻留判定点的可选三账本原语（opt-in，
//! 绑定 `pool` feature）：每个参与者拥有构造期定死、不可被他人占用的
//! `reserved_bytes` 静态保底（闲时不外借），超出自身剩余保底的认领在
//! `elastic_enabled == true` 时竞争共享弹性池 `elastic_capacity = total - Σreserve`。
//!
//! 账本只计**池内 idle 驻留的逻辑字节**（入池归还时认领、借出时释放），不是进程
//! RSS 上限，也不约束已借出但仍存活对象的 `in-use` 字节；对象存活数与 idle 容量
//! 仍由 `ObjectPool` 既有 `alive` / `max` / `idle_cap` 独立约束。
//!
//! # 承重顺序不变量（ADR 0013 §3.2）
//!
//! - admit **先源账本后全局 `held`**：`reserved_held[p]`（或 `elastic_held`）CAS
//!   过自身硬顶后，才对 `held` 做现值过滤 CAS；`held` 失败则回滚已加的源账并拒收。
//!   反序会让未过源顶的认领虚占 `held`（phantom 压力）而虚杀他人保底认领。
//! - release **先 `held` 后源账本**：只使同源后续认领瞬态偏严，不影响正确性。
//! - 各账本硬顶由各自 CAS 闭包现值保证，因此静息态恒有
//!   `held == Σ reserved_held + elastic_held` 且 `held <= total`；瞬态读数是多原子
//!   非原子快照，不要求逐次相等。Aggregated 模式下 `held` 指聚合读数 `held()`
//!   （裸 `held` 原子恒 0）。所有认领/回卷均为无锁 CAS（零 `Mutex`）。
//!
//! # 账本模式（T0/T1/T2，opt-in）
//!
//! [`LedgerMode`] 选择全局 `held` 总账的维护形态（默认 [`LedgerMode::GlobalCap`]，
//! 经 [`TieredByteBudget::new`] 构造即为 T0，语义与本模块既有行为逐位一致）：
//!
//! - **T0 `GlobalCap`**：admit 源账本 CAS 后再以 `held <= total` 现值过滤 CAS
//!   确认，全局拒绝回滚源账——上文「承重顺序不变量」即为此模式而写。
//! - **T1 `CounterOnly`**：全局确认步恒成功（admit 线性化点 = 源 CAS），`held`
//!   退化为无条件 `fetch_add`（认领）/checked `fetch_sub`（回卷）维护的观测计数；
//!   无过滤、无回滚路径（源配额拒收 SourceQuotaUnavailable 仍可能）。
//! - **T2 `Aggregated`**：热路径零全局 RMW（认领单 CAS、回卷单 checked_sub），
//!   `held()` 改为 Σ源账本聚合读数（静息精确、并发近似，仅显式读数 O(P)）。
//!
//! T1/T2 下 [`RejectReason::GlobalCapFull`] 结构性不可达（Σ源账本静态容量 ==
//! total 逐点封顶，C1 证明 §3），[`TieredByteBudget::rejected_global_cap`] 恒 0；
//! 计数恒等式、回卷对称契约与来源判别语义三形态一致。
//!

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// 参与者源账槽的缓存行隔离封装：`#[repr(align(64))]` 让 `Vec<AlignedSlot>` 的元素
/// 步长恒为 64B 倍数，相邻参与者的 admit/give_back CAS 不再互相踢行。
///
/// 同族先例（同 crate 内已验证形态）：`objpool::Shard` 的 `#[repr(align(64))]`——
/// 「相邻片挤同一行会让多线程各记各的账时互相踢行（伪共享），实测足以把扩展比
/// 压到 1 以下」。本仓消费方（xray-buf 分片账本）2026-12-29 布局探针同族实证：
/// 裸 `Mutex<Shard>` 步长 168B（非 64 倍数），分片 i 的记账尾字段与分片 i+1 的
/// 锁字实测同处一条 64B 缓存行；对齐后步长 256B、行隔离复测为 false。
///
/// 收益口径（诚实登记）：伪共享轴需要 ≥2 参与者高频并发写相邻槽才能行使；单
/// participant 形态（xray 侧现网 harness）结构上测不出收益。多参与者的扩展比
/// 收益数字归 udf 侧自建基准（ADR 0013 §8），本改动只消除已知的布局伪共享面。
#[repr(align(64))]
struct AlignedSlot(AtomicUsize);

/// 参与者数量上界（构造期防不受信无限注册；纯字节接口不含动态注册）。
pub const MAX_PARTICIPANTS: usize = 64;

/// 单个参与者的静态分层配置（构造期传入，之后不可变）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TierSpec {
    /// 静态保底字节数：不可被其他参与者认领；`0` 合法（无保底，仅靠 elastic）。
    pub reserved_bytes: usize,
    /// 是否允许在自身剩余保底不足时认领共享弹性区。为 `false` 时不触碰弹性账。
    pub elastic_enabled: bool,
}

/// 一次成功认领的来源账本——回卷时必须原样传回 [`TieredByteBudget::give_back_for`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimSource {
    /// 来自调用参与者自身的 `reserved_bytes` 保底账本。
    Reserve,
    /// 来自所有 `elastic_enabled` 参与者共享的弹性账本。
    Elastic,
}

/// 认领被拒的原因分账（ADR 0013 §10.5 冻结契约，用于区分配置死区与全局满仓）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectReason {
    /// 源账本 CAS 已成功、随后全局 `held` CAS 因达 `total` 顶被拒（源账已回滚）。
    GlobalCapFull,
    /// 两源均未认领成功：自身剩余保底不足，且 elastic 被禁用或弹性余量不足
    /// （含 `reserve=0, elastic_enabled=false` 等配置死区）。属现有容量因丢弃口径。
    SourceQuotaUnavailable,
}

impl fmt::Display for RejectReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GlobalCapFull => f.write_str("global held cap full"),
            Self::SourceQuotaUnavailable => f.write_str(
                "source quota path unavailable (reserve short and elastic disabled/full)",
            ),
        }
    }
}

impl std::error::Error for RejectReason {}

/// 认领被拒的类型化错误（ADR 0013 §3.2 / §10.5），携带 [`RejectReason`] 原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetentionDenied {
    reason: RejectReason,
}

impl RetentionDenied {
    /// 本次拒收的具体原因分类（[`RejectReason::GlobalCapFull`] 或
    /// [`RejectReason::SourceQuotaUnavailable`]）。
    pub const fn reason(&self) -> RejectReason {
        self.reason
    }

    fn new(reason: RejectReason) -> Self {
        Self { reason }
    }
}

impl fmt::Display for RetentionDenied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "tiered byte budget claim denied: {}", self.reason)
    }
}

impl std::error::Error for RetentionDenied {}

/// 全局 `held` 总账的维护模式（ADR 0013 账本三形态；opt-in，默认 T0 零变化）。
///
/// 总量硬顶的结构性论证见 C1 证明（reports/2026-12-26-b-ledger-c1-proof.md §3）：
/// 各来源账本由自身 CAS 现值硬顶（`reserved_held[p] <= reserved_bytes[p]`、
/// `elastic_held <= elastic_capacity`）且 Σ静态容量 == total，故任意交织下
/// Σ源账本 ≤ total 恒成立——T1/T2 据此移除全局过滤 CAS。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LedgerMode {
    /// T0（默认，`new` 路径）：源账本 CAS 过顶后，再以 `held <= total` 现值过滤
    /// CAS 确认；全局拒绝时回滚源账并返回 [`RejectReason::GlobalCapFull`]。
    GlobalCap,
    /// T1（诊断对照）：全局确认步恒成功（admit 线性化点 = 源账本 CAS），`held`
    /// 仅以无条件 `fetch_add`（认领）/checked `fetch_sub`（回卷）维护 O(1) 观测
    /// 计数；无准入过滤、无回滚路径；源配额拒收
    /// [`RejectReason::SourceQuotaUnavailable`] 仍可能，正确调用下
    /// [`RejectReason::GlobalCapFull`] 不可达
    /// （[`crate::tiered_budget::TieredByteBudget::rejected_global_cap`] 恒 0）。
    CounterOnly,
    /// T2（目标候选）：热路径零全局 RMW——认领只写成功来源账本（单 CAS admit、
    /// 单 checked_sub 回卷），`held()` 改为 Σ源账本聚合读数（O(P)，仅显式读数）；
    /// 静息精确、并发近似（非线性化快照，禁用于准入），`GlobalCapFull` 不可达。
    Aggregated,
}
/// 某一时刻的「近似」预算快照（FP-1/3A，V4.0 §2.4）。字段来自多次独立的 `Relaxed`
/// 原子读取（非同一线性化点）。
///
/// 注意：本类型**不是同步事务快照**；并发借还时各字段不可做精确交叉加减，只有
/// 静息期才满足精确守恒（`global_total_held == Σ_p reserved_held(p) +
/// global_elastic_held`）。读取顺序固定为 reserve → elastic → 全局 held。
///
/// 语义边界（rustdoc 契约）：
/// ① 只计池内 **idle 驻留字节**（非 RSS、非借出中对象——借出对象不占本预算）；
/// ② elastic **无按参与者拆分计数**：禁把 `global_elastic_held` 归给单池、禁用
///    `global_total_held - participant_reserved_held` 推单池 elastic（某参与者的
///    idle 占用只能近似为其 `participant_reserved_held` + 未观测 elastic 份额）；
/// ③ 热路径 `try_take_for`/`give_back_for` 为本快照**新增 0 计数、0 原子写**——
///    三个字段全部复用既有原子读数，不引入任何新原子变量。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApproximateBudgetSnapshot {
    /// 指定参与者的 reserve 子账占用字节（取自 `reserved_held(participant)`）。
    pub participant_reserved_held: usize,
    /// 预算全局总占用字节 `held()`（含全部参与者的 reserve 与 elastic，含 idle 驻留）。
    pub global_total_held: usize,
    /// 预算全局 elastic 占用字节（内部 `elastic_held()` 全局原子值；无按参与者拆分）。
    pub global_elastic_held: usize,
}

/// 静态保底 + 共享弹性的三账本字节预算器（ADR 0013 §2.1 S / §3.2）。
///
/// 硬保证：参与者 `p` 认领 `n <= reserved_bytes(p) - reserved_held(p)` 且 `n > 0`
/// （或 `n == 0` 零字节认领）时**恒成功**——只要调用方遵守对称回卷契约。
/// 结构性保证仅覆盖「`n` 不超过自身剩余保底」的认领；对象大于剩余保底时转入
/// elastic 竞争或正常拒收，属机制定义而非缺陷。
///
/// 配置纪律（ADR §2.2 / §3.5）：reserve 按真实保护需要配置，建议
/// `Σreserve <= 50% total`——过高保底在闲时闲置不外借，会压低全局利用率
/// （与 Linux `lowmem_reserve_ratio` 的保护-浪费权衡同构）。
/// `elastic_enabled == false` 且 `reserved_bytes == 0` 的参与者永远无法认领
/// 任何非零字节（合法但通常无意义）。
///
/// 本类型线程安全、内部零 `Mutex`、认领/回卷热路径零堆分配。
///
/// # Examples
///
/// ```
/// use skeleton_infra::tiered_budget::{ClaimSource, TierSpec, TieredByteBudget};
///
/// let budget = TieredByteBudget::new(
///     100,
///     &[
///         TierSpec { reserved_bytes: 20, elastic_enabled: true },
///         TierSpec { reserved_bytes: 20, elastic_enabled: true },
///     ],
/// );
/// assert_eq!(budget.try_take_for(0, 20), Ok(ClaimSource::Reserve));
/// assert_eq!(budget.try_take_for(0, 10), Ok(ClaimSource::Elastic));
/// assert_eq!(budget.reserved_held(0), 20);
/// assert_eq!(budget.elastic_held(), 10);
/// budget.give_back_for(0, ClaimSource::Elastic, 10);
/// budget.give_back_for(0, ClaimSource::Reserve, 20);
/// assert_eq!(budget.held(), 0);
/// ```
pub struct TieredByteBudget {
    total: usize,
    elastic_capacity: usize,
    tiers: Vec<TierSpec>,
    held: AtomicUsize,
    // 全局 held 总账原子：GlobalCap 下为准入硬顶账、CounterOnly 下为纯观测计数；
    // Aggregated 下热路径零写、恒保持构造初值 0（读数一律走聚合 Self::held，
    // Debug 亦然）。保留字段避免三形态结构布局分叉；T2 下读它恒 0，勿当真值。
    mode: LedgerMode,
    // 参与者源账槽：`AlignedSlot` 每槽独占一条 cache line（原 `Vec<AtomicUsize>` 裸槽
    // 8B 步长，相邻参与者的高频 CAS 互相踢行——伪共享）。隔离依据见 `AlignedSlot` 文档。
    reserved_held: Vec<AlignedSlot>,
    elastic_held: AtomicUsize,
    granted_reserve: AtomicUsize,
    granted_elastic: AtomicUsize,
    rejected_global_cap: AtomicUsize,
    rejected_source_quota: AtomicUsize,
}

impl TieredByteBudget {
    /// 构造 T0（[`LedgerMode::GlobalCap`]）形态预算器（fail-fast，纪律同
    /// [`crate::objpool::ByteBudget::new`]）；其余模式经 [`Self::with_ledger_mode`]。
    ///
    /// 与对象池接线的语义（认领/回卷发生点、idle 驻留口径）见
    /// [`crate::objpool::ObjectPool::with_tiered_byte_quota`]；本类型只提供认领
    /// （[`Self::try_take_for`]）与对称回卷（[`Self::give_back_for`]）原语，不关心
    /// 字节来自什么对象。
    ///
    /// 配置在构造期校验后不可变（不可 resize、不可动态增删参与者）；本接口按原始
    /// 字节配置，不做对象尺寸向下取整（调用方若需按 `obj_size` 对齐，应在传入前
    /// 自行以 checked 整数运算取整并核对件数）。
    ///
    /// # Panics
    ///
    /// - `total == 0`；
    /// - `tiers` 为空，或 `tiers.len() > MAX_PARTICIPANTS`；
    /// - `Σreserved_bytes` `checked_add` 溢出，或 `Σreserved_bytes > total`（含 `total + 1`）。
    pub fn new(total: usize, tiers: &[TierSpec]) -> Arc<Self> {
        Self::with_ledger_mode(total, tiers, LedgerMode::GlobalCap)
    }

    /// 构造三账本预算器并选定全局账本维护模式（fail-fast，校验纪律同 [`Self::new`]）。
    ///
    /// [`LedgerMode::GlobalCap`] 即 [`Self::new`] 的既有语义（T0，零变化）；
    /// [`LedgerMode::CounterOnly`] / [`LedgerMode::Aggregated`] 为 opt-in 诊断对照
    /// 与目标候选形态。T1/T2 的正确性论证见 C1 证明（reports/
    /// 2026-12-26-b-ledger-c1-proof.md）：源账本 CAS 即线性化点，
    /// [`RejectReason::GlobalCapFull`] 结构性不可达（[`Self::rejected_global_cap`]
    /// 恒 0），观测面差异见 [`Self::held`] 文档。模式选型由消融基准裁决
    /// （ADR 0013 §8），本构造器只提供形态本身，不改变任何认领/回卷契约。
    ///
    /// # Examples
    ///
    /// ```
    /// use skeleton_infra::tiered_budget::{ClaimSource, LedgerMode, TierSpec, TieredByteBudget};
    ///
    /// // T2：热路径零全局 RMW；held() 改为源账本聚合读数。
    /// let budget = TieredByteBudget::with_ledger_mode(
    ///     100,
    ///     &[TierSpec { reserved_bytes: 40, elastic_enabled: true }],
    ///     LedgerMode::Aggregated,
    /// );
    /// assert_eq!(budget.try_take_for(0, 40), Ok(ClaimSource::Reserve));
    /// assert_eq!(budget.try_take_for(0, 30), Ok(ClaimSource::Elastic));
    /// // 静息态聚合读数精确守恒：
    /// assert_eq!(budget.held(), 70);
    /// assert_eq!(budget.available(), 30);
    /// budget.give_back_for(0, ClaimSource::Elastic, 30);
    /// budget.give_back_for(0, ClaimSource::Reserve, 40);
    /// assert_eq!(budget.held(), 0);
    /// // T1/T2 下全局顶满拒收结构性不可达：
    /// assert_eq!(budget.rejected_global_cap(), 0);
    /// ```
    ///
    /// # Panics
    ///
    /// - `total == 0`；
    /// - `tiers` 为空，或 `tiers.len() > MAX_PARTICIPANTS`；
    /// - `Σreserved_bytes` `checked_add` 溢出，或 `Σreserved_bytes > total`（含 `total + 1`）。
    pub fn with_ledger_mode(total: usize, tiers: &[TierSpec], mode: LedgerMode) -> Arc<Self> {
        assert!(total > 0, "TieredByteBudget::new: total must be non-zero");
        assert!(
            !tiers.is_empty(),
            "TieredByteBudget::new: tiers must be non-empty"
        );
        assert!(
            tiers.len() <= MAX_PARTICIPANTS,
            "TieredByteBudget::new: too many tiers (max {MAX_PARTICIPANTS})"
        );
        let mut reserved_sum = 0usize;
        for tier in tiers {
            reserved_sum = reserved_sum
                .checked_add(tier.reserved_bytes)
                .expect("TieredByteBudget::new: sum of reserved_bytes overflows usize");
        }
        assert!(
            reserved_sum <= total,
            "TieredByteBudget::new: sum of reserved_bytes exceeds total"
        );
        Self {
            total,
            elastic_capacity: total - reserved_sum,
            tiers: tiers.to_vec(),
            mode,
            held: AtomicUsize::new(0),
            reserved_held: (0..tiers.len()).map(|_| AlignedSlot(AtomicUsize::new(0))).collect(),
            elastic_held: AtomicUsize::new(0),
            granted_reserve: AtomicUsize::new(0),
            granted_elastic: AtomicUsize::new(0),
            rejected_global_cap: AtomicUsize::new(0),
            rejected_source_quota: AtomicUsize::new(0),
        }
        .into()
    }

    /// 为 `participant` 认领 `n` 字节（idle 留存判定点）。
    ///
    /// 分支顺序（ADR §3.2）：
    /// 1. `n == 0`：不触碰任何账本原子，返回 `Ok(ClaimSource::Reserve)`，计入
    ///    认领成功与 reserve 来源计数；回卷 `give_back_for(..., Reserve, 0)` 为零操作。
    /// 2. 自身剩余 reserve 足够：先 CAS 自身 `reserved_held` 后 CAS `held`；若 `held`
    ///    已满则回滚自身 `reserved_held` 并返回原因 [`RejectReason::GlobalCapFull`]。
    /// 3. 自身剩余 reserve 不足：仅当 `elastic_enabled` 为真时尝试 `elastic_held`
    ///    → `held`（同样先源后全局、`held` 拒收则回滚源账并返回 `GlobalCapFull`）；
    ///    elastic 禁用或弹性源 CAS 未成功（两源均未占成）返回
    ///    [`RejectReason::SourceQuotaUnavailable`]。`held` 拒收时转其它源语义等价
    ///    且回滚已保证账本干净，故各源回滚后直接以对应原因拒收。
    ///
    /// 各 [`LedgerMode`] 的差异只在源账本 CAS 成功后的全局确认步：T0（默认）做
    /// `held <= total` 过滤 CAS（失败回滚源账）；T1/T2 跳过全局过滤（全局确认步
    /// 恒成功），[`RejectReason::GlobalCapFull`] 不可达，且 admit 线性化点 =
    /// 源账本 CAS。
    ///
    /// # Examples
    ///
    /// ```
    /// use skeleton_infra::tiered_budget::{RejectReason, TierSpec, TieredByteBudget};
    ///
    /// // 单参与者：保底 60B、禁弹性（配置死区形态，用最小配置演示拒收分类）。
    /// let budget = TieredByteBudget::new(100, &[TierSpec { reserved_bytes: 60, elastic_enabled: false }]);
    /// // 保底内认领恒成功（结构性保证）：
    /// assert!(budget.try_take_for(0, 60).is_ok());
    /// // 超出自身剩余保底且 elastic_enabled == false：结构性拒收，不影响已认领账本。
    /// let denied = budget.try_take_for(0, 1).unwrap_err();
    /// assert_eq!(denied.reason(), RejectReason::SourceQuotaUnavailable);
    /// assert_eq!(budget.held(), 60);
    /// ```
    ///
    /// # Panics
    ///
    /// `participant >= participant_count()`：参与者索引在池构造期绑定，运行期越界属
    /// 内部调用 bug（同 `ByteBudget` fail-fast 纪律；含 `n == 0` 时也先做越界断言）。
    pub fn try_take_for(
        &self,
        participant: usize,
        n: usize,
    ) -> Result<ClaimSource, RetentionDenied> {
        assert!(
            participant < self.tiers.len(),
            "TieredByteBudget::try_take_for: participant index out of range"
        );
        let result = self.try_take_inner(participant, n);
        match result {
            Ok(ClaimSource::Reserve) => {
                self.granted_reserve.fetch_add(1, Ordering::Relaxed);
            }
            Ok(ClaimSource::Elastic) => {
                self.granted_elastic.fetch_add(1, Ordering::Relaxed);
            }
            Err(err) => match err.reason() {
                RejectReason::GlobalCapFull => {
                    self.rejected_global_cap.fetch_add(1, Ordering::Relaxed);
                }
                RejectReason::SourceQuotaUnavailable => {
                    self.rejected_source_quota.fetch_add(1, Ordering::Relaxed);
                }
            },
        }
        result
    }

    /// 对称回卷先前由 [`Self::try_take_for`] 成功认领的 `n` 字节。
    ///
    /// 顺序与 admit 相反：**先减 `held`、再按 `source` 减源账本**（减少期间源账本
    /// 偏高 ⇒ 后续同源认领更严，只影响瞬态余量不影响安全）。各 [`LedgerMode`]
    /// 差异：T0/T1 都先减全局 `held`（前者是准入硬顶账、后者是纯观测计数），再减
    /// 源账本；T2 无全局步，只减**一个**源账本（单 checked_sub CAS，无回补路径）。
    /// 减账均用 `checked_sub` CAS：闭包返回 `None` 时该原子不写盘、绝不 wrap 成
    /// 巨值；T0/T1 下源账下溢时**先将刚减的 `held` 回补到调用前数值、再 fail-fast
    /// panic**，故即使 `catch_unwind` 后继续调用也不会留下半修改状态（回补量恰为
    /// 本步刚减且未写进任何源账的量，必恢复原值）。但调用方契约仍要求对称配对——
    /// 本补偿只保证账本不被破坏，不替调用方修正错账来源。
    ///
    /// # 调用方契约（非对称属违约）
    ///
    /// 每次调用必须精确匹配某次成功 `try_take_for` 的 `(participant, ClaimSource, n)`
    /// （`n == 0` 除外，直接短路零操作）。传错来源或传错（但在界内的）`participant`
    /// 不会触发数组越界 panic，但会破坏三账本归属并在超额时触发下溢 panic；刻意
    /// 非对称调用属记账 bug，本类型不做兜底猜测。`mem::forget` 式漏归还是保守方向
    /// （只少减不超账）。
    ///
    /// # Panics
    ///
    /// - `participant >= participant_count()`（含 `n == 0`）；
    /// - 减账将致 `held`（仅 T0/T1）或对应源账本下溢（记账 bug，fail-fast）。
    pub fn give_back_for(&self, participant: usize, source: ClaimSource, n: usize) {
        assert!(
            participant < self.tiers.len(),
            "TieredByteBudget::give_back_for: participant index out of range"
        );
        if n == 0 {
            return;
        }
        // 回卷序（ADR §3.2）：先全局后源账本。GlobalCap/CounterOnly 都维护 held
        // （硬顶账/观测计数）；Aggregated 无全局热路径账，单步源账 checked_sub 即完成。
        if self.mode != LedgerMode::Aggregated {
            self.held
                .fetch_update(Ordering::AcqRel, Ordering::Relaxed, |h| h.checked_sub(n))
                .expect("TieredByteBudget::give_back_for: held underflow (bookkeeping bug)");
        }
        let source_result = match source {
            ClaimSource::Reserve => self.reserved_held[participant].0.fetch_update(
                Ordering::AcqRel,
                Ordering::Relaxed,
                |r| r.checked_sub(n),
            ),
            ClaimSource::Elastic => {
                self.elastic_held
                    .fetch_update(Ordering::AcqRel, Ordering::Relaxed, |e| e.checked_sub(n))
            }
        };
        if source_result.is_err() {
            // 先回补 held 再 panic（Aggregated 从未写过 held，无需回补）：源账未扣减，
            // held 必须恢复，不留半修改状态。
            if self.mode != LedgerMode::Aggregated {
                self.held.fetch_add(n, Ordering::AcqRel);
            }
            panic!("TieredByteBudget::give_back_for: source ledger underflow (bookkeeping bug)");
        }
    }

    /// 预算总额（构造期定死，不可 resize）。
    pub fn total(&self) -> usize {
        self.total
    }

    /// 当前全局已认领逻辑字节（reserve + elastic 合计）。
    ///
    /// - [`LedgerMode::GlobalCap`] / [`LedgerMode::CounterOnly`]：单原子 `Relaxed`
    ///   读（O(1)）。CounterOnly 的计数增量在源 CAS 之后落地，并发窗内读数是
    ///   非线性化近似，静息精确。
    /// - [`LedgerMode::Aggregated`]：Σ_p reserved_held(p) + elastic_held 聚合读数
    ///   （O(P)，P ≤ [`MAX_PARTICIPANTS`]，checked_add 组装——账本坏账 panic，绝不
    ///   saturating 掩盖）。**静息精确**；**并发近似**（多次独立原子读数，非线性化
    ///   快照，禁用于准入/正确性判断）；值域恒 `[0, total]`（C1 定理 T1：各源账本
    ///   逐点 ≤ 自身静态容量，Σ静态容量 == total）。
    pub fn held(&self) -> usize {
        if self.mode == LedgerMode::Aggregated {
            self.aggregated_held()
        } else {
            self.held.load(Ordering::Relaxed)
        }
    }

    /// 全局剩余可认领字节（`total - held()`，非负由 `held <= total` 不变量保证）。
    /// Aggregated 模式下 `held()` 为聚合读数（静息精确、并发近似），聚合值恒
    /// `<= total`（C1 定理 T1），减法不下溢。
    pub fn available(&self) -> usize {
        self.total - self.held()
    }
    /// T2 聚合读数：Σ reserved_held + elastic_held（checked_add 组装；禁
    /// saturating——坏账必须在读数面 fail-fast，而非被饱和值掩盖）。
    fn aggregated_held(&self) -> usize {
        let mut sum = self.elastic_held.load(Ordering::Relaxed);
        for slot in &self.reserved_held {
            sum = sum
                .checked_add(slot.0.load(Ordering::Relaxed))
                .expect("TieredByteBudget: aggregated held overflow (bookkeeping bug)");
        }
        sum
    }

    /// 共享弹性区总容量（`total - Σreserved_bytes`，构造期定死；恒可能为 0）。
    pub fn elastic_capacity(&self) -> usize {
        self.elastic_capacity
    }

    /// 共享弹性区当前已认领字节（`Relaxed` 快照）。
    pub fn elastic_held(&self) -> usize {
        self.elastic_held.load(Ordering::Relaxed)
    }

    /// 弹性区剩余字节（`elastic_capacity - elastic_held()`）。
    pub fn elastic_available(&self) -> usize {
        self.elastic_capacity - self.elastic_held()
    }

    /// 参与者总数（构造期定死）。
    pub fn participant_count(&self) -> usize {
        self.tiers.len()
    }

    /// 参与者 `participant` 的静态保底总额（构造期定死）。
    ///
    /// # Panics
    ///
    /// `participant >= participant_count()`。
    pub fn reserved_bytes(&self, participant: usize) -> usize {
        self.tiers[participant].reserved_bytes
    }

    /// 参与者 `participant` 当前 reserve 账本已认领字节（`Relaxed` 快照）。
    ///
    /// # Panics
    ///
    /// `participant >= participant_count()`。
    pub fn reserved_held(&self, participant: usize) -> usize {
        self.reserved_held[participant].0.load(Ordering::Relaxed)
    }

    /// 参与者 `participant` 当前剩余保底字节。
    ///
    /// # Panics
    ///
    /// `participant >= participant_count()`。
    pub fn reserved_available(&self, participant: usize) -> usize {
        self.tiers[participant]
            .reserved_bytes
            .saturating_sub(self.reserved_held(participant))
    }

    /// 「近似」预算快照（FP-1/3A，零热路径增量：0 新计数、0 新原子写）。
    ///
    /// 读取顺序固定：先 `reserved_held(participant)`，再 `elastic_held()`，最后
    /// `held()`——多次独立 `Relaxed` 读数，**非同一线性化点**；并发借还窗口内可能
    /// 不满足瞬时相加恒等式（`global_total_held == Σ_p reserved_held(p) +
    /// global_elastic_held` 只在无并发静息窗保证）。字段语义与禁做推论见
    /// [`ApproximateBudgetSnapshot`] 类型文档。Aggregated 模式下
    /// `global_total_held` 为源账本聚合读数（语义同 [`Self::held`]）。
    ///
    /// # Panics
    ///
    /// `participant >= participant_count()`：与 [`Self::reserved_held`] 保持同一
    /// 越界 panic 行为（直接委托，不另造错误类型）。
    pub fn approximate_snapshot_for(&self, participant: usize) -> ApproximateBudgetSnapshot {
        let participant_reserved_held = self.reserved_held(participant);
        let global_elastic_held = self.elastic_held();
        let global_total_held = self.held();
        ApproximateBudgetSnapshot {
            participant_reserved_held,
            global_total_held,
            global_elastic_held,
        }
    }

    /// 累计认领尝试次数（含 `n == 0`）。静息/所有操作线程停止后恒等于
    /// `granted() + rejected()`；并发下它是多个独立 `Relaxed` 原子读数的组合，
    /// 非同一原子快照，可能不满足与单次瞬态计数读数的交叉恒等。
    pub fn attempts(&self) -> usize {
        self.granted() + self.rejected()
    }

    /// 累计认领成功次数（含 `n == 0` 认领）。静息态等于
    /// `granted_reserve() + granted_elastic()`；并发下为两次独立 `Relaxed` 读数之和，
    /// 不保证与分项计数或 `held` 单次读数构成同一瞬时截面。
    pub fn granted(&self) -> usize {
        self.granted_reserve.load(Ordering::Relaxed) + self.granted_elastic.load(Ordering::Relaxed)
    }

    /// 累计认领拒收总数 = `rejected_global_cap() + rejected_source_quota()`（并发下
    /// 为两次独立 `Relaxed` 读数之和；静息态精确等于总拒收笔数）。单次拒收只增
    /// 其中一个分项计数器，拒收计数本身不计量越界/下溢等 panic 路径。
    pub fn rejected(&self) -> usize {
        self.rejected_global_cap.load(Ordering::Relaxed)
            + self.rejected_source_quota.load(Ordering::Relaxed)
    }

    /// 累计因全局 `held` 顶满被拒次数（对应 [`RejectReason::GlobalCapFull`]，
    /// 源账已回滚）；`Relaxed` 单调累计读数。仅 [`LedgerMode::GlobalCap`] 可能
    /// 非零：T1/T2 下该拒收结构性不可达（C1 推论 T3），读数恒 0。
    pub fn rejected_global_cap(&self) -> usize {
        self.rejected_global_cap.load(Ordering::Relaxed)
    }

    /// 累计因源配额不可用被拒次数（对应 [`RejectReason::SourceQuotaUnavailable`]，
    /// 自身剩余保底不足且 elastic 禁用或已满）；可用于观测配置死区，`Relaxed` 单调累计。
    pub fn rejected_source_quota(&self) -> usize {
        self.rejected_source_quota.load(Ordering::Relaxed)
    }

    /// 累计由 reserve 账本满足的成功认领次数（含 `n == 0` 认领，ADR §3.2 m-E 口径）。
    pub fn granted_reserve(&self) -> usize {
        self.granted_reserve.load(Ordering::Relaxed)
    }

    /// 累计由 elastic 账本满足的成功认领次数。
    pub fn granted_elastic(&self) -> usize {
        self.granted_elastic.load(Ordering::Relaxed)
    }

    /// 总拒收计数的历史命名别名（返回 [`Self::rejected`]，**不是**仅源配额拒收）：
    /// 保留以兼容本模块早期草案的读数命名。ADR §3.5 原名下只指正常容量因拒收，
    /// 为避免与「总预算满 `GlobalCapFull`」混账误导排查，分因观测请改用
    /// [`Self::rejected_source_quota`] 与 [`Self::rejected_global_cap`]；本别名仅表示
    /// 所有拒收笔数之和（静息态 `== rejected() == attempts() - granted()`）。
    pub fn reserve_exhausted_reject(&self) -> usize {
        self.rejected()
    }

    /// 保底隔离违规计数（他人侵占本参与者保底或超 reserve cap）：**恒 0**。
    ///
    /// 这是硬否决指标而非普通诊断计数：各源账本由独立 CAS 现值硬顶保护，结构上
    /// 不存在他人触碰本参与者 reserve 的路径，故该读数恒为 0；非 0 即产品缺陷。
    pub fn reserve_isolation_violation(&self) -> usize {
        0
    }

    fn try_take_inner(&self, participant: usize, n: usize) -> Result<ClaimSource, RetentionDenied> {
        if n == 0 {
            return Ok(ClaimSource::Reserve);
        }
        let reserved_limit = self.tiers[participant].reserved_bytes;
        let reserved_slot = &self.reserved_held[participant].0;
        if reserved_slot
            .fetch_update(Ordering::AcqRel, Ordering::Relaxed, |r| {
                r.checked_add(n).filter(|&end| end <= reserved_limit)
            })
            .is_ok()
        {
            if self.confirm_global_cap(n) {
                return Ok(ClaimSource::Reserve);
            }
            self.rollback_source(reserved_slot, n, "reserve");
            return Err(RetentionDenied::new(RejectReason::GlobalCapFull));
        }
        if self.tiers[participant].elastic_enabled
            && self
                .elastic_held
                .fetch_update(Ordering::AcqRel, Ordering::Relaxed, |e| {
                    e.checked_add(n).filter(|&end| end <= self.elastic_capacity)
                })
                .is_ok()
        {
            if self.confirm_global_cap(n) {
                return Ok(ClaimSource::Elastic);
            }
            self.rollback_source(&self.elastic_held, n, "elastic");
            return Err(RetentionDenied::new(RejectReason::GlobalCapFull));
        }
        Err(RetentionDenied::new(RejectReason::SourceQuotaUnavailable))
    }

    /// 源账本 CAS 成功后的全局确认步（只裁决 admit 是否继续，不改变来源归属）。
    ///
    /// - [`LedgerMode::GlobalCap`]：`held <= total` 现值过滤 CAS；`false` = 全局
    ///   顶满，调用方必须回滚源账（T0 既有语义）。
    /// - [`LedgerMode::CounterOnly`]：无条件 `fetch_add` 维护观测计数——admit 已在
    ///   源 CAS 线性化，正确调用下过滤永不为拒（C1 推论 T2），恒 `true`。
    /// - [`LedgerMode::Aggregated`]：热路径零全局写（C1 定理 T1 结构封顶），恒 `true`。
    fn confirm_global_cap(&self, n: usize) -> bool {
        match self.mode {
            LedgerMode::GlobalCap => self
                .held
                .fetch_update(Ordering::AcqRel, Ordering::Relaxed, |h| {
                    h.checked_add(n).filter(|&end| end <= self.total)
                })
                .is_ok(),
            LedgerMode::CounterOnly => {
                self.held.fetch_add(n, Ordering::Relaxed);
                true
            }
            LedgerMode::Aggregated => true,
        }
    }

    /// 全局拒绝后的源账回滚（checked：下溢 = 记账 bug，fail-fast panic）。
    fn rollback_source(&self, slot: &AtomicUsize, n: usize, what: &'static str) {
        let reverted = slot.fetch_update(Ordering::AcqRel, Ordering::Relaxed, |r| r.checked_sub(n));
        assert!(
            reverted.is_ok(),
            "TieredByteBudget: {what} rollback underflow (bookkeeping bug)"
        );
    }
}

impl fmt::Debug for TieredByteBudget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TieredByteBudget")
            .field("total", &self.total)
            .field("ledger_mode", &self.mode)
            .field("held", &self.held())
            .field("elastic_capacity", &self.elastic_capacity)
            .field("elastic_held", &self.elastic_held())
            .finish()
    }
}

#[cfg(test)]
mod pr_a_snapshot_tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::thread;

    /// T-05：静息期 `global_total == Σ reserve + global_elastic`；越界与
    /// `reserved_held` 同 panic。零分配断言在本 crate 的
    /// `tests/tiered_pool_budget.rs` 独立测试二进制内用 CountingAllocator 钉死
    /// （lib 测试二进制按 memgov 不变量禁装 CountingAllocator 全局分配器）。
    #[test]
    fn approximate_snapshot_static_identity_and_bounds() {
        let budget = TieredByteBudget::new(
            100,
            &[
                TierSpec {
                    reserved_bytes: 20,
                    elastic_enabled: true,
                },
                TierSpec {
                    reserved_bytes: 30,
                    elastic_enabled: false,
                },
            ],
        );
        assert_eq!(budget.try_take_for(0, 15), Ok(ClaimSource::Reserve));
        assert_eq!(budget.try_take_for(1, 30), Ok(ClaimSource::Reserve));
        assert_eq!(budget.try_take_for(0, 10), Ok(ClaimSource::Elastic));

        // 静息态恒等式（无并发静止窗）
        let s0 = budget.approximate_snapshot_for(0);
        let s1 = budget.approximate_snapshot_for(1);
        assert_eq!(s0.participant_reserved_held, 15);
        assert_eq!(s1.participant_reserved_held, 30);
        assert_eq!(s0.global_elastic_held, 10);
        assert_eq!(s0.global_total_held, 55);
        assert_eq!(s1.global_total_held, 55);
        let sum_reserved = s0.participant_reserved_held + s1.participant_reserved_held;
        assert_eq!(
            s0.global_total_held,
            sum_reserved + s0.global_elastic_held,
            "静息期恒等式 global_total == Σ reserve + global_elastic"
        );
    }

    /// T-05（越界面）：`approximate_snapshot_for` 越界与 `reserved_held` 同 panic
    /// （直接委托 `[participant]` 索引 panic，不另造错误类型）。
    #[test]
    #[should_panic(expected = "index out of bounds")]
    fn approximate_snapshot_out_of_bounds_matches_reserved_held_panic() {
        let budget = TieredByteBudget::new(
            100,
            &[TierSpec {
                reserved_bytes: 10,
                elastic_enabled: false,
            }],
        );
        let _ = budget.approximate_snapshot_for(1);
    }

    /// T-06：并发借还时字段均为真实原子读值且非负（近似快照不承诺静息恒等式）；
    /// `try_take_for`/`give_back_for` 函数体零改动由 PR 的 `git diff` 单独核对。
    #[test]
    fn approximate_snapshot_concurrent_relaxation_documented() {
        let budget = TieredByteBudget::new(
            4096,
            &[TierSpec {
                reserved_bytes: 512,
                elastic_enabled: true,
            }; 4],
        );
        let stop = Arc::new(AtomicBool::new(false));
        let mut js = Vec::new();
        for p in 0..4usize {
            let (b, st) = (Arc::clone(&budget), Arc::clone(&stop));
            js.push(thread::spawn(move || {
                let mut i = 0usize;
                while !st.load(Ordering::Relaxed) {
                    let n = 16 + (i % 5) * 32;
                    if let Ok(src) = b.try_take_for(p, n) {
                        b.give_back_for(p, src, n);
                    }
                    let s = b.approximate_snapshot_for(p);
                    assert!(s.participant_reserved_held <= 512);
                    assert!(s.global_total_held <= b.total());
                    assert!(s.global_elastic_held <= b.elastic_capacity());
                    i += 1;
                }
            }));
        }
        for _ in 0..2000 {
            let _ = budget.approximate_snapshot_for(0);
        }
        stop.store(true, Ordering::Relaxed);
        for j in js {
            j.join().unwrap();
        }
        // 静息后恢复精确恒等式
        let mut sum = 0usize;
        for p in 0..4 {
            sum += budget.reserved_held(p);
        }
        assert_eq!(budget.held(), sum + budget.elastic_held());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(reserved_bytes: usize, elastic_enabled: bool) -> TierSpec {
        TierSpec {
            reserved_bytes,
            elastic_enabled,
        }
    }

    #[test]
    fn config_rejects_invalid_invariants() {
        assert!(std::panic::catch_unwind(|| TieredByteBudget::new(0, &[spec(0, true)])).is_err());
        assert!(std::panic::catch_unwind(|| TieredByteBudget::new(100, &[])).is_err());
        assert!(
            std::panic::catch_unwind(|| TieredByteBudget::new(100, &[spec(101, true)])).is_err(),
            "Σreserve == total + 1 must panic"
        );
        assert!(
            std::panic::catch_unwind(|| {
                TieredByteBudget::new(100, &[spec(usize::MAX, true), spec(1, true)])
            })
            .is_err(),
            "checked_add overflow must panic, never wrap or saturate"
        );
        let too_many = vec![spec(0, true); MAX_PARTICIPANTS + 1];
        assert!(std::panic::catch_unwind(|| TieredByteBudget::new(100, &too_many)).is_err());
    }

    #[test]
    fn config_accepts_exact_sum_zero_reserves_and_max_participants() {
        let exact = TieredByteBudget::new(100, &[spec(40, false), spec(60, true)]);
        assert_eq!(exact.elastic_capacity(), 0);
        assert_eq!(exact.participant_count(), 2);

        let zeros = TieredByteBudget::new(usize::MAX, &[spec(0, true), spec(0, false)]);
        assert_eq!(zeros.elastic_capacity(), usize::MAX);
        assert_eq!(zeros.reserved_bytes(0), 0);

        let full = vec![spec(1, true); MAX_PARTICIPANTS];
        let at_max = TieredByteBudget::new(MAX_PARTICIPANTS, &full);
        assert_eq!(at_max.participant_count(), MAX_PARTICIPANTS);
    }

    #[test]
    fn reserve_and_elastic_sources_and_release_conservation() {
        let budget = TieredByteBudget::new(100, &[spec(30, true), spec(20, false)]);
        assert_eq!(budget.try_take_for(0, 20), Ok(ClaimSource::Reserve));
        assert_eq!(budget.reserved_held(0), 20);
        assert_eq!(budget.elastic_held(), 0);

        // 对象大于剩余 reserve（10）但 elastic 有余量 → 整笔走 Elastic（无部分认领）。
        assert_eq!(budget.try_take_for(0, 11), Ok(ClaimSource::Elastic));
        assert_eq!(budget.reserved_held(0), 20);
        assert_eq!(budget.elastic_held(), 11);

        // participant 1 的 elastic_enabled=false：reserve 满后不可借 elastic → SourceQuotaUnavailable。
        assert_eq!(budget.try_take_for(1, 20), Ok(ClaimSource::Reserve));
        let err = budget.try_take_for(1, 1).unwrap_err();
        assert_eq!(err.reason(), RejectReason::SourceQuotaUnavailable);
        assert_eq!(budget.elastic_held(), 11);

        budget.give_back_for(0, ClaimSource::Elastic, 11);
        budget.give_back_for(0, ClaimSource::Reserve, 20);
        budget.give_back_for(1, ClaimSource::Reserve, 20);
        assert_eq!(budget.held(), 0);
        assert_eq!(budget.elastic_held(), 0);
        assert_eq!(budget.reserved_held(0), 0);
        assert_eq!(budget.reserved_held(1), 0);
    }

    #[test]
    fn zero_byte_and_overflow_inputs() {
        let budget = TieredByteBudget::new(10, &[spec(4, true)]);
        assert_eq!(budget.try_take_for(0, 0), Ok(ClaimSource::Reserve));
        assert_eq!(budget.held(), 0);
        assert_eq!(budget.reserved_held(0), 0);
        assert_eq!(budget.elastic_held(), 0);
        assert_eq!(budget.granted(), 1);
        assert_eq!(budget.granted_reserve(), 1);
        budget.give_back_for(0, ClaimSource::Reserve, 0);
        assert_eq!(budget.held(), 0);

        let err = budget.try_take_for(0, usize::MAX).unwrap_err();
        assert_eq!(err.reason(), RejectReason::SourceQuotaUnavailable);
        assert_eq!(budget.held(), 0);
        assert_eq!(budget.reserved_held(0), 0);
        assert_eq!(budget.elastic_held(), 0);
        assert_eq!(budget.rejected(), 1);
        assert_eq!(budget.rejected_source_quota(), 1);
        assert_eq!(budget.rejected_global_cap(), 0);
    }

    #[test]
    fn counters_reconcile_and_isolation_violation_stays_zero() {
        let budget = TieredByteBudget::new(30, &[spec(10, true), spec(10, true)]);
        assert_eq!(budget.try_take_for(0, 10), Ok(ClaimSource::Reserve));
        assert_eq!(budget.try_take_for(0, 5), Ok(ClaimSource::Elastic));
        let err = budget.try_take_for(0, 16).unwrap_err();
        assert_eq!(err.reason(), RejectReason::SourceQuotaUnavailable);
        assert_eq!(budget.attempts(), 3);
        assert_eq!(budget.granted(), 2);
        assert_eq!(budget.rejected(), 1);
        assert_eq!(budget.rejected_source_quota(), 1);
        assert_eq!(budget.rejected_global_cap(), 0);
        assert_eq!(budget.granted_reserve(), 1);
        assert_eq!(budget.granted_elastic(), 1);
        assert_eq!(budget.reserve_exhausted_reject(), 1);
        assert_eq!(budget.reserve_isolation_violation(), 0);
    }

    #[test]
    fn out_of_range_participant_panics_even_for_zero_and_elastic_release() {
        let budget = TieredByteBudget::new(100, &[spec(10, true)]);
        assert!(std::panic::catch_unwind(|| budget.try_take_for(1, 0)).is_err());
        assert!(std::panic::catch_unwind(|| budget.try_take_for(1, 10)).is_err());
        assert!(
            std::panic::catch_unwind(|| budget.give_back_for(1, ClaimSource::Elastic, 0)).is_err()
        );
        assert!(
            std::panic::catch_unwind(|| budget.give_back_for(1, ClaimSource::Elastic, 10)).is_err()
        );
        assert_eq!(budget.held(), 0);
        // 越界 panic 不计入认领尝试/拒收计数。
        assert_eq!(budget.attempts(), 0);
        assert_eq!(budget.rejected(), 0);
        assert_eq!(budget.rejected_global_cap(), 0);
        assert_eq!(budget.rejected_source_quota(), 0);
    }

    #[test]
    fn rollback_on_held_cap_rejection_restores_source_ledger() {
        // 防御性不可达分支覆盖（非真实在途窗口）：正常对称契约 + admit 源先序下代数恒有
        // `held <= Σ源账 <= total`（线性化前缀满足 Σ源账 − held >= 0），因此源 CAS 成功后
        // `held` CAS 在正常黑盒并发中不会满额失败，`held=100, source=0` 连瞬态都构造不出。
        // 此处直接写私有 `held` 破坏不变量，仅为确定性触发回滚代码、验证其本身正确且不泄漏。
        let budget = TieredByteBudget::new(100, &[spec(20, true), spec(0, true)]);
        budget.held.store(100, Ordering::Relaxed);
        let err = budget.try_take_for(0, 15).unwrap_err();
        assert_eq!(err.reason(), RejectReason::GlobalCapFull);
        assert_eq!(budget.reserved_held(0), 0, "reserve rollback must not leak");
        assert_eq!(budget.elastic_held(), 0);
        assert_eq!(
            budget.held(),
            100,
            "held must stay at preloaded value after rollback"
        );
        assert_eq!(budget.rejected(), 1);
        assert_eq!(budget.rejected_global_cap(), 1);
        assert_eq!(budget.rejected_source_quota(), 0);
        assert_eq!(budget.granted(), 0);

        // 独立实例专测 elastic 源账回滚：participant 1 reserve=0 直达 elastic 分支。
        let elastic_budget = TieredByteBudget::new(100, &[spec(20, true), spec(0, true)]);
        elastic_budget.held.store(100, Ordering::Relaxed);
        let err_e = elastic_budget.try_take_for(1, 8).unwrap_err();
        assert_eq!(err_e.reason(), RejectReason::GlobalCapFull);
        assert_eq!(
            elastic_budget.elastic_held(),
            0,
            "elastic rollback must not leak"
        );
        assert_eq!(elastic_budget.held(), 100);
        assert_eq!(elastic_budget.rejected_global_cap(), 1);
        assert_eq!(elastic_budget.rejected_source_quota(), 0);
        assert_eq!(elastic_budget.rejected(), 1);
    }

    #[test]
    fn reject_reason_public_paths_and_panics_not_counted() {
        // 公开 API 确定性触发 SourceQuotaUnavailable 的两种形态：
        // ① reserve 满且 elastic 禁用；② reserve 不足且 elastic 满（或混合 elastic 满）。
        let budget = TieredByteBudget::new(40, &[spec(10, false), spec(10, true), spec(0, false)]);
        assert_eq!(budget.try_take_for(0, 10), Ok(ClaimSource::Reserve));
        let e1 = budget.try_take_for(0, 1).unwrap_err();
        assert_eq!(e1.reason(), RejectReason::SourceQuotaUnavailable);
        assert_eq!(
            e1.to_string(),
            format!(
                "tiered byte budget claim denied: {}",
                RejectReason::SourceQuotaUnavailable
            )
        );

        // participant 1 先认领 10 reserve 与 10 elastic（把 elastic_cap = 20 填满 10 后仍差 10）：
        // elastic_capacity = 40 - 20 = 20。p2 reserve=0 elastic=false 认领必 SourceQuotaUnavailable。
        let e2 = budget.try_take_for(2, 1).unwrap_err();
        assert_eq!(e2.reason(), RejectReason::SourceQuotaUnavailable);

        assert_eq!(budget.try_take_for(1, 10), Ok(ClaimSource::Reserve));
        assert_eq!(budget.try_take_for(1, 20), Ok(ClaimSource::Elastic)); // elastic 现占 20 满（elastic_cap=20）
        assert_eq!(budget.elastic_held(), 20);
        // 混合 elastic 满：p1 剩余 reserve = 0、elastic 也满 → SourceQuotaUnavailable。
        let e3 = budget.try_take_for(1, 3).unwrap_err();
        assert_eq!(e3.reason(), RejectReason::SourceQuotaUnavailable);
        // p0 elastic 禁用 + reserve 已满 → SourceQuotaUnavailable。
        let e4 = budget.try_take_for(0, 2).unwrap_err();
        assert_eq!(e4.reason(), RejectReason::SourceQuotaUnavailable);

        assert_eq!(budget.rejected_source_quota(), 4);
        assert_eq!(budget.rejected_global_cap(), 0);
        assert_eq!(budget.rejected(), 4);
        assert_eq!(budget.attempts(), 7); // 3 次 Ok + 4 次 Err

        // 下溢 panic（含源下溢回补路径）不计入任何认领/拒收计数，也不改变账本。
        let before_held = budget.held();
        let before_r1 = budget.reserved_held(1);
        assert!(
            std::panic::catch_unwind(|| budget.give_back_for(1, ClaimSource::Elastic, 999))
                .is_err()
        );
        assert!(
            std::panic::catch_unwind(|| budget.give_back_for(2, ClaimSource::Reserve, 1)).is_err()
        );
        assert!(std::panic::catch_unwind(|| budget.try_take_for(99, 1)).is_err());
        assert_eq!(budget.held(), before_held);
        assert_eq!(budget.reserved_held(1), before_r1);
        assert_eq!(budget.rejected(), 4);
        assert_eq!(budget.rejected_source_quota(), 4);
        assert_eq!(budget.rejected_global_cap(), 0);
        assert_eq!(budget.granted(), 3);
        assert_eq!(budget.attempts(), 7);
    }

    #[test]
    fn give_back_underflow_panics_without_wrapping_ledgers() {
        let budget = TieredByteBudget::new(100, &[spec(10, true)]);
        assert_eq!(budget.try_take_for(0, 10), Ok(ClaimSource::Reserve));
        // held 足够（10），但错误地从 Elastic 源扣 10 → Elastic 源下溢，回补 held 后 panic。
        assert!(
            std::panic::catch_unwind(|| budget.give_back_for(0, ClaimSource::Elastic, 10)).is_err()
        );
        // 源下溢 panic 后三个账本读数必须与调用前完全一致，且计数器未被误增。
        assert_eq!(
            budget.held(),
            10,
            "held must be compensated before source underflow panic"
        );
        assert_eq!(
            budget.reserved_held(0),
            10,
            "reserve ledger must stay unchanged"
        );
        assert_eq!(
            budget.elastic_held(),
            0,
            "elastic ledger must not wrap or change"
        );
        assert_eq!(budget.granted(), 1);
        assert_eq!(budget.rejected(), 0);
        assert_eq!(budget.rejected_global_cap(), 0);
        assert_eq!(budget.rejected_source_quota(), 0);
        assert_eq!(budget.attempts(), 1);
        // catch_unwind 后实例继续可用：正常对称归还仍成功归零（不触发二次下溢）。
        budget.give_back_for(0, ClaimSource::Reserve, 10);
        assert_eq!(budget.held(), 0);
        assert_eq!(budget.reserved_held(0), 0);

        // 跨参与者错账导致目标 reserve 源下溢：同样回补 held、账本完全恢复。
        let cross = TieredByteBudget::new(100, &[spec(10, false), spec(10, false)]);
        assert_eq!(cross.try_take_for(0, 10), Ok(ClaimSource::Reserve));
        assert!(
            std::panic::catch_unwind(|| cross.give_back_for(1, ClaimSource::Reserve, 5)).is_err()
        );
        assert_eq!(cross.held(), 10);
        assert_eq!(cross.reserved_held(0), 10);
        assert_eq!(cross.reserved_held(1), 0);
        assert_eq!(cross.granted(), 1);
        assert_eq!(cross.rejected(), 0);
        cross.give_back_for(0, ClaimSource::Reserve, 10);
        assert_eq!(cross.held(), 0);

        // 首步 held 下溢：held 闭包不写盘即 panic，账本与计数器同样不变。
        let fresh = TieredByteBudget::new(100, &[spec(10, true)]);
        assert!(
            std::panic::catch_unwind(|| fresh.give_back_for(0, ClaimSource::Reserve, 1)).is_err()
        );
        assert_eq!(fresh.held(), 0);
        assert_eq!(fresh.reserved_held(0), 0);
        assert_eq!(fresh.granted(), 0);
        assert_eq!(fresh.rejected(), 0);
        assert_eq!(fresh.attempts(), 0);
    }
}

// ═══ 账本模式（T1/T2）验收：C1 证明 §7 七组判别测试中的 1-6 组 ═══
// （第 7 组池接线闭环在 tests/tiered_ledger_modes.rs——需要 pool feature 的
// ObjectPool 面。）

#[cfg(test)]
mod ledger_mode_tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::thread;

    fn spec(reserved_bytes: usize, elastic_enabled: bool) -> TierSpec {
        TierSpec {
            reserved_bytes,
            elastic_enabled,
        }
    }

    const DIAG_MODES: [LedgerMode; 2] = [LedgerMode::CounterOnly, LedgerMode::Aggregated];

    /// 无外部依赖的确定性 SplitMix64 PRNG（同 tests/tiered_budget.rs 惯例，固定
    /// seed 可复现）。
    struct Rng(u64);

    impl Rng {
        fn next_u64(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }

        fn below(&mut self, upper: usize) -> usize {
            (self.next_u64() % (upper as u64)) as usize
        }
    }

    /// 静息守恒三查：`held() == Σ源账本`（聚合读数精确性）、逐账本不超静态顶、
    /// 全局不超 total。单线程驱动的每一步都是静息点。
    fn assert_quiescent_conservation(budget: &TieredByteBudget) {
        let sum_reserved: usize = (0..budget.participant_count())
            .map(|p| budget.reserved_held(p))
            .sum();
        assert_eq!(
            budget.held(),
            sum_reserved + budget.elastic_held(),
            "quiescent held must equal the sum of source ledgers"
        );
        assert!(budget.held() <= budget.total());
        for p in 0..budget.participant_count() {
            assert!(budget.reserved_held(p) <= budget.reserved_bytes(p));
        }
        assert!(budget.elastic_held() <= budget.elastic_capacity());
    }

    /// 证明 §7-①：静息守恒——随机认领/回卷序列周期采样，`held()` 每步精确等于
    /// Σ源账本；结算后三账本精确归零，计数恒等式保持。
    #[test]
    fn ledger_mode_resting_conservation_exact_under_random_claim_give() {
        for mode in DIAG_MODES {
            let budget = TieredByteBudget::with_ledger_mode(
                1000,
                &[spec(200, true), spec(150, true), spec(50, false)],
                mode,
            );
            let mut rng = Rng(0x0DDE1E5EED5E);
            let mut in_flight: Vec<(usize, ClaimSource, usize)> = Vec::new();
            for step in 0..2000usize {
                let participant = rng.below(3);
                let n = rng.below(120);
                if rng.below(2) == 0 || in_flight.is_empty() {
                    if let Ok(source) = budget.try_take_for(participant, n) {
                        in_flight.push((participant, source, n));
                    }
                } else {
                    let idx = rng.below(in_flight.len());
                    let (p, source, n) = in_flight.swap_remove(idx);
                    budget.give_back_for(p, source, n);
                }
                if step % 50 == 0 {
                    assert_quiescent_conservation(&budget);
                }
            }
            for (p, source, n) in in_flight {
                budget.give_back_for(p, source, n);
            }
            assert_quiescent_conservation(&budget);
            assert_eq!(budget.held(), 0, "{mode:?}: must reconcile to exactly zero");
            for p in 0..3 {
                assert_eq!(budget.reserved_held(p), 0);
            }
            assert_eq!(budget.elastic_held(), 0);
            assert_eq!(budget.attempts(), budget.granted() + budget.rejected());
            assert_eq!(
                budget.rejected(),
                budget.rejected_global_cap() + budget.rejected_source_quota()
            );
        }
    }

    /// 证明 §7-②：并发压力——8 线程 × 4 participant 混合认领/回卷（认领暂存
    /// 线程内、停止后统一回卷），主线程全程采样全局读数恒 ≤ total；结束后三账本
    /// 归零、GlobalCapFull 计数为零。
    #[test]
    fn ledger_mode_concurrent_pressure_respects_cap_and_reconciles() {
        for mode in DIAG_MODES {
            let budget = TieredByteBudget::with_ledger_mode(
                4096,
                &[
                    spec(512, true),
                    spec(512, true),
                    spec(512, true),
                    spec(512, true),
                ],
                mode,
            );
            let stop = Arc::new(AtomicBool::new(false));
            let progress: Vec<Arc<AtomicUsize>> =
                (0..8).map(|_| Arc::new(AtomicUsize::new(0))).collect();
            let mut workers = Vec::new();
            for p in 0..4usize {
                for w in 0..2usize {
                    let (b, st, pr) = (
                        Arc::clone(&budget),
                        Arc::clone(&stop),
                        Arc::clone(&progress[p * 2 + w]),
                    );
                    workers.push(thread::spawn(move || {
                        let mut in_flight: Vec<(ClaimSource, usize)> = Vec::new();
                        let mut i = 0usize;
                        while !st.load(Ordering::Relaxed) {
                            let n = 16 + (i % 8) * 64;
                            if in_flight.len() < 8 {
                                if let Ok(source) = b.try_take_for(p, n) {
                                    in_flight.push((source, n));
                                }
                            } else {
                                let (source, n) = in_flight.swap_remove(i % in_flight.len());
                                b.give_back_for(p, source, n);
                            }
                            i += 1;
                            pr.fetch_add(1, Ordering::Relaxed);
                        }
                        for (source, n) in in_flight {
                            b.give_back_for(p, source, n);
                        }
                    }));
                }
            }
            // 最小迭代数闸：主线程采样循环带退出条件——全体 worker 实际推进
            // ≥ MIN_WORKER_ITERS 轮才提前停（SPIN_CAP 兜底防死等）；慢 CI 上
            // 「worker 从未真正起跑」由循环后的计数断言变红，不静默放行。
            const MIN_WORKER_ITERS: usize = 256;
            const SPIN_CAP: usize = 100_000;
            for spin in 0..SPIN_CAP {
                let held = budget.held();
                assert!(
                    held <= budget.total(),
                    "{mode:?}: global read {held} must never exceed total"
                );
                assert!(budget.elastic_held() <= budget.elastic_capacity());
                if spin % 8 == 0
                    && progress
                        .iter()
                        .all(|pr| pr.load(Ordering::Relaxed) >= MIN_WORKER_ITERS)
                {
                    break;
                }
                std::thread::yield_now();
            }
            stop.store(true, Ordering::Relaxed);
            for w in workers {
                w.join()
                    .expect("worker must not panic (ledger underflow = bookkeeping bug)");
            }
            for (p, pr) in progress.iter().enumerate() {
                assert!(
                    pr.load(Ordering::Relaxed) > 0,
                    "worker {p} made no progress: concurrent pressure never ran"
                );
            }
            assert_quiescent_conservation(&budget);
            assert_eq!(budget.held(), 0);
            assert_eq!(budget.elastic_held(), 0);
            assert_eq!(
                budget.rejected_global_cap(),
                0,
                "{mode:?}: GlobalCapFull unreachable"
            );
        }
    }

    /// 证明 §7-③：源顶判别不变——reserved_bytes 恰顶可领、+1 超顶拒；
    /// elastic_capacity == 0 死区；reserve 不足 + elastic 满拒收分类
    /// SourceQuotaUnavailable，拒收零写盘、分类计数正确。
    #[test]
    fn ledger_mode_source_quota_boundary_classification_unchanged() {
        for mode in DIAG_MODES {
            // reserved_bytes[p] 恰顶 vs +1（禁 elastic：超顶必拒）。
            let b = TieredByteBudget::with_ledger_mode(100, &[spec(30, false)], mode);
            assert_eq!(b.try_take_for(0, 29), Ok(ClaimSource::Reserve));
            assert_eq!(b.try_take_for(0, 1), Ok(ClaimSource::Reserve));
            let err = b.try_take_for(0, 1).unwrap_err();
            assert_eq!(err.reason(), RejectReason::SourceQuotaUnavailable);
            assert_eq!(b.held(), 30);
            assert_eq!(b.rejected_source_quota(), 1);
            assert_eq!(b.rejected_global_cap(), 0);

            // elastic_capacity == 0 死区（Σreserve == total）。
            let dead = TieredByteBudget::with_ledger_mode(40, &[spec(40, true)], mode);
            assert_eq!(dead.elastic_capacity(), 0);
            assert_eq!(dead.try_take_for(0, 40), Ok(ClaimSource::Reserve));
            let err = dead.try_take_for(0, 1).unwrap_err();
            assert_eq!(err.reason(), RejectReason::SourceQuotaUnavailable);
            assert_eq!(dead.held(), 40, "rejection must not touch any ledger");

            // reserve 不足 + elastic 满 → SourceQuotaUnavailable。
            let mix = TieredByteBudget::with_ledger_mode(40, &[spec(10, true)], mode);
            assert_eq!(mix.try_take_for(0, 10), Ok(ClaimSource::Reserve));
            assert_eq!(mix.try_take_for(0, 30), Ok(ClaimSource::Elastic));
            let err = mix.try_take_for(0, 1).unwrap_err();
            assert_eq!(err.reason(), RejectReason::SourceQuotaUnavailable);
            assert_eq!(mix.reserved_held(0), 10);
            assert_eq!(mix.elastic_held(), 30);
            assert_eq!(mix.held(), 40);
            assert_eq!(mix.rejected(), mix.rejected_source_quota());
            assert_eq!(mix.attempts(), mix.granted() + mix.rejected());
        }
    }

    /// 证明 §7-④：GlobalCapFull 不可达钉——T1/T2 满压（单线程灌满 + 并发抢压）
    /// 下 `rejected_global_cap()` 恒 0，拒收分类恒 SourceQuotaUnavailable。
    #[test]
    fn ledger_mode_global_cap_full_never_recorded() {
        for mode in DIAG_MODES {
            // 单线程：Σreserve 60 + elastic 60 全灌满（held == total）。
            let budget =
                TieredByteBudget::with_ledger_mode(120, &[spec(30, true), spec(30, true)], mode);
            assert_eq!(budget.try_take_for(0, 30), Ok(ClaimSource::Reserve));
            assert_eq!(budget.try_take_for(1, 30), Ok(ClaimSource::Reserve));
            assert_eq!(budget.try_take_for(0, 30), Ok(ClaimSource::Elastic));
            assert_eq!(budget.try_take_for(1, 30), Ok(ClaimSource::Elastic));
            assert_eq!(budget.held(), 120);
            for p in 0..2 {
                for _ in 0..8 {
                    let err = budget.try_take_for(p, 1).unwrap_err();
                    assert_eq!(err.reason(), RejectReason::SourceQuotaUnavailable);
                }
            }
            assert_eq!(budget.rejected_global_cap(), 0);
            assert_eq!(budget.rejected(), budget.rejected_source_quota());
            let claims = [
                (0, ClaimSource::Reserve, 30),
                (1, ClaimSource::Reserve, 30),
                (0, ClaimSource::Elastic, 30),
                (1, ClaimSource::Elastic, 30),
            ];
            for (p, source, n) in claims {
                budget.give_back_for(p, source, n);
            }
            assert_eq!(budget.held(), 0);

            // 并发臂：4 线程抢压同一预算，全部拒收必为源顶因。
            let budget = TieredByteBudget::with_ledger_mode(
                256,
                &[
                    spec(32, true),
                    spec(32, true),
                    spec(32, true),
                    spec(32, true),
                ],
                mode,
            );
            let stop = Arc::new(AtomicBool::new(false));
            let progress: Vec<Arc<AtomicUsize>> =
                (0..4).map(|_| Arc::new(AtomicUsize::new(0))).collect();
            let mut workers = Vec::new();
            for (p, pr) in progress.iter().enumerate() {
                let (b, st, pr) = (Arc::clone(&budget), Arc::clone(&stop), Arc::clone(pr));
                workers.push(thread::spawn(move || {
                    let mut in_flight: Vec<(ClaimSource, usize)> = Vec::new();
                    let mut i = 0usize;
                    while !st.load(Ordering::Relaxed) {
                        let n = 8 + (i % 4) * 24;
                        if in_flight.len() < 4 {
                            if let Ok(source) = b.try_take_for(p, n) {
                                in_flight.push((source, n));
                            }
                        } else {
                            let (source, n) = in_flight.swap_remove(i % in_flight.len());
                            b.give_back_for(p, source, n);
                        }
                        i += 1;
                        pr.fetch_add(1, Ordering::Relaxed);
                    }
                    for (source, n) in in_flight {
                        b.give_back_for(p, source, n);
                    }
                }));
            }
            // 最小迭代数闸（替 2000 次 yield 空转）：全体 worker 真实推进
            // ≥ MIN_WORKER_ITERS 轮并发抢压后才停；未达标由计数断言红。
            const MIN_WORKER_ITERS: usize = 256;
            const SPIN_CAP: usize = 100_000;
            for _ in 0..SPIN_CAP {
                if progress
                    .iter()
                    .all(|pr| pr.load(Ordering::Relaxed) >= MIN_WORKER_ITERS)
                {
                    break;
                }
                std::thread::yield_now();
            }
            stop.store(true, Ordering::Relaxed);
            for w in workers {
                w.join().expect("pressure worker must not panic");
            }
            for (p, pr) in progress.iter().enumerate() {
                assert!(
                    pr.load(Ordering::Relaxed) > 0,
                    "worker {p} made no progress: concurrent pressure never ran"
                );
            }
            assert_eq!(
                budget.rejected_global_cap(),
                0,
                "{mode:?}: concurrent full pressure must never classify GlobalCapFull"
            );
            assert_eq!(budget.rejected(), budget.rejected_source_quota());
            assert_eq!(budget.held(), 0);
        }
    }

    /// 证明 §7-⑤：回卷错配 fail-fast——错误来源/跨参与者回卷下溢 panic，账本
    /// 完全未破坏（T1 的 held 已回补；T2 无全局步），计数器不被 panic 污染，
    /// catch_unwind 后实例继续可用。
    #[test]
    fn ledger_mode_give_back_mismatch_fails_fast_without_corruption() {
        for mode in DIAG_MODES {
            let budget =
                TieredByteBudget::with_ledger_mode(100, &[spec(10, true), spec(10, false)], mode);
            assert_eq!(budget.try_take_for(0, 10), Ok(ClaimSource::Reserve));
            // 错源回卷 → Elastic 源下溢 panic。
            assert!(
                std::panic::catch_unwind(|| budget.give_back_for(0, ClaimSource::Elastic, 10))
                    .is_err()
            );
            assert_eq!(
                budget.held(),
                10,
                "held must be intact after mismatch panic"
            );
            assert_eq!(budget.reserved_held(0), 10);
            assert_eq!(budget.elastic_held(), 0);
            // 跨参与者错账 → p1 reserve 下溢 panic。
            assert!(
                std::panic::catch_unwind(|| budget.give_back_for(1, ClaimSource::Reserve, 1))
                    .is_err()
            );
            assert_eq!(budget.reserved_held(1), 0);
            assert_eq!(budget.held(), 10);
            // T2 钉：热路径从未触碰全局 held 原子（恒为构造初值 0）。
            if mode == LedgerMode::Aggregated {
                assert_eq!(
                    budget.held.load(Ordering::Relaxed),
                    0,
                    "T2 admit/give_back must never write the global held atomic"
                );
            }
            assert_eq!(budget.granted(), 1);
            assert_eq!(budget.rejected(), 0);
            assert_eq!(budget.attempts(), 1);
            // 实例仍可用：对称归还精确归零。
            budget.give_back_for(0, ClaimSource::Reserve, 10);
            assert_eq!(budget.held(), 0);
            assert_eq!(budget.reserved_held(0), 0);
        }
    }

    /// 证明 §7-⑥：n == 0 全分支零触碰——不写任何账本原子（含 T1 计数、T2 聚合
    /// 各源），仅按 m-E 口径计入 reserve 成功计数；越界断言先于零操作短路。
    #[test]
    fn ledger_mode_zero_byte_claim_touches_no_ledger() {
        for mode in DIAG_MODES {
            let budget = TieredByteBudget::with_ledger_mode(100, &[spec(10, true)], mode);
            assert_eq!(budget.try_take_for(0, 0), Ok(ClaimSource::Reserve));
            assert_eq!(budget.held(), 0);
            assert_eq!(budget.reserved_held(0), 0);
            assert_eq!(budget.elastic_held(), 0);
            assert_eq!(
                budget.held.load(Ordering::Relaxed),
                0,
                "n==0 must not touch the global held ledger"
            );
            assert_eq!(
                budget.granted_reserve(),
                1,
                "n==0 counts as reserve-granted (m-E)"
            );
            assert_eq!(budget.attempts(), 1);
            budget.give_back_for(0, ClaimSource::Reserve, 0);
            assert_eq!(budget.held(), 0);
            assert_eq!(budget.attempts(), 1, "give_back is not an attempt");
            assert!(std::panic::catch_unwind(|| budget.try_take_for(1, 0)).is_err());
        }
    }

    /// 坏账判别（禁 saturating 钉）：Aggregated 下直接毒化源账本原子，`held()`
    /// 聚合读数必须 checked_add fail-fast panic（catch_unwind 验证），绝不以
    /// 饱和值掩盖账本错误；毒化前同型读数正常返回（判别力自证）。
    #[test]
    fn ledger_mode_aggregated_held_panics_on_corrupted_source_ledger() {
        let budget = TieredByteBudget::with_ledger_mode(
            100,
            &[spec(40, true), spec(20, true)],
            LedgerMode::Aggregated,
        );
        assert_eq!(budget.try_take_for(0, 40), Ok(ClaimSource::Reserve));
        // 对照臂：毒化前聚合读数正常。
        assert_eq!(budget.held(), 40);
        // 毒化 elastic 源账为巨值：40（在途 reserve）+ usize::MAX 溢出 ⇒ panic。
        budget.elastic_held.store(usize::MAX, Ordering::Relaxed);
        assert!(std::panic::catch_unwind(|| budget.held()).is_err());
        // 毒化 reserved 源账超静态容量：1 + usize::MAX 溢出 ⇒ panic（不做饱和掩盖）。
        budget.elastic_held.store(1, Ordering::Relaxed);
        budget.reserved_held[0].0.store(usize::MAX, Ordering::Relaxed);
        assert!(std::panic::catch_unwind(|| budget.held()).is_err());
    }
}
