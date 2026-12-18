//! G06（#282 D06-2）冻结面：`flush` 成功的机器可判定耐久档。
//!
//! [`JournalPort::flush`](crate::JournalPort::flush) 的 `Ok` 到达「实现声明
//! 的持久化边界」，但边界等级此前只在实现文档里自述——内存后端可以合法
//! `Ok`（仅进程内可见），JSONL 参考实现 flush + sync_all（掉电真持久）。
//! 消费方无法在通用代码里表达「至少要进程崩溃后可恢复」，也无法在接入时
//! 拒绝能力不足的后端。
//!
//! 本模块冻结最小 capability 协议：
//!
//! - [`DurabilityLevel`]：单调递增的耐久档词表（进程内 < 进程崩溃 < OS
//!   崩溃 < 掉电 < 远端副本确认），严格分档、不得混称。
//! - [`DurabilityCapability`]：只读 capability 查询——构造期确定、实例
//!   生命周期内不变；消费方在启动时校验（`durability() >= 需求档`）。
//!
//! # 分档定义（每档只承诺下界）
//!
//! | 档 | 承诺（flush `Ok` 后） | 不承诺 |
//! |---|---|---|
//! | [`DurabilityLevel::ProcessVisible`] | 本进程内可见 | 任何跨崩溃存续 |
//! | [`DurabilityLevel::ProcessCrash`] | 进程崩溃（信号/abort）重启后已 flush 前缀可恢复 | OS 崩溃、掉电 |
//! | [`DurabilityLevel::OsCrash`] | 文件数据已过 OS 持久化边界：OS 崩溃/掉电后已 flush 前缀内容可恢复 | 目录项持久性（见下） |
//! | [`DurabilityLevel::PowerLoss`] | 内容与目录项均已过持久化边界：掉电后文件本身与前缀都存留 | 主机整体损毁 |
//! | [`DurabilityLevel::RemoteReplicated`] | 远端副本确认提交：单主机整体损毁后可恢复 | — |
//!
//! **file sync 与 directory-entry sync 不得混称**：`OsCrash` 档只承诺文件
//! 数据边界；新建文件「是否存留」取决于目录项是否过界——实现若只做前者，
//! 必须在文档声明「新文件可能在掉电后整体消失」，不得把该风险计入
//! `PowerLoss` 档。平台差异（Linux/其他 Unix/macOS/Windows 的 sync 语义与
//! 实际可达档位）归实现方能力矩阵，本契约不泛化任何平台结论。
//!
//! # 冻结决策
//!
//! 1. **capability 构造期确定**：同一实例生命周期内
//!    [`DurabilityCapability::durability`] 恒返回同档（运行时漂移 = 实现
//!    违约）；消费方在启动时读取校验，不做运行期重协商。
//! 2. **未实现本 trait = 不可机器判定**：消费方只能按实现文档自述处理，
//!    或按最低档假设 / 拒绝接入。迁移面：后端实现本 trait 即获得机器可
//!    判定接入；存量 [`crate::JournalPort`] 实现零破坏（加法面）。
//! 3. **`RemoteReplicated` 的报告前提**：实现须同时满足本地掉电档承诺
//!    （先本地持久、后复制确认）才可报告本档；做不到本地掉电持久的复制
//!    后端不得报告（如实报告实际组合或选择不实现本 trait）。禁止
//!    「布尔 durable」式模糊面。
//! 4. 与 [`crate::FlushUnsupported`] 的关系：无持久化位的后端从 `flush`
//!    显式返回 `FlushUnsupported`；它若实现本 trait，如实报告
//!    [`DurabilityLevel::ProcessVisible`]——typed 拒绝优于 `Ok` 静默谎报。

/// flush `Ok` 的耐久档（issue#282 D06-2 冻结词表；单调递增，可用 `>=`
/// 表达「至少要某档」的接入门槛）。
///
/// `#[non_exhaustive]` 留演进位；`Ord` 即承诺强度序——下游比较合法、
///穷尽 match 须带通配臂。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum DurabilityLevel {
    /// flush `Ok` 仅承诺本进程内可见（内存账本的合法档；与
    /// [`crate::FlushUnsupported`] 族配对的最低档）。
    ProcessVisible,
    /// 进程崩溃（信号/abort）重启后，已 flush 前缀可恢复；OS 崩溃、掉电
    /// 不在承诺内。
    ProcessCrash,
    /// 文件数据已过 OS 持久化边界：OS 崩溃/掉电后已 flush 前缀内容可恢复；
    /// **目录项持久性不在本档承诺内**（新建文件的存留性由实现文档声明）。
    OsCrash,
    /// 内容与目录项均已过持久化边界：掉电后文件本身与已 flush 前缀都
    /// 存留；主机整体损毁不在承诺内。
    PowerLoss,
    /// 远端副本确认提交：单主机整体损毁后可恢复（报告前提见模块文档
    /// 冻结决策③：须同时满足本地 [`DurabilityLevel::PowerLoss`] 承诺）。
    RemoteReplicated,
}

/// 机器可判定的耐久 capability（issue#282 D06-2 冻结协议）。
///
/// 实现方义务：构造期确定档位、实例生命周期内恒定；报告档位 = `flush`
/// `Ok` 实际达到的下界，不虚报。消费方义务：按需在启动时校验
/// （`durability() >= 需求档`），未实现本 trait 的后端按不可机器判定处理。
///
/// 接入门槛示例：消费方在启动时拒绝能力不足的后端。
///
/// ```
/// use skeleton::journal_durability::{DurabilityCapability, DurabilityLevel};
/// use std::cmp::Ordering;
///
/// /// 内存账本：进程内可见，flush 无更外层持久位。
/// struct MemJournal;
/// impl DurabilityCapability for MemJournal {
///     fn durability(&self) -> DurabilityLevel {
///         DurabilityLevel::ProcessVisible
///     }
/// }
///
/// /// 掉电档文件账本（示例声明形状）。
/// struct SyncedFileJournal;
/// impl DurabilityCapability for SyncedFileJournal {
///     fn durability(&self) -> DurabilityLevel {
///         DurabilityLevel::PowerLoss
///     }
/// }
///
/// fn require_at_least<J: DurabilityCapability>(
///     journal: &J,
///     needed: DurabilityLevel,
/// ) -> Result<(), &'static str> {
///     match journal.durability().cmp(&needed) {
///         Ordering::Less => Err("backend durability below required level"),
///         _ => Ok(()),
///     }
/// }
///
/// assert!(require_at_least(&SyncedFileJournal, DurabilityLevel::PowerLoss).is_ok());
/// // 内存账本够不到进程崩溃档：接入被显式拒绝，不静默降级。
/// assert!(require_at_least(&MemJournal, DurabilityLevel::ProcessCrash).is_err());
/// ```
pub trait DurabilityCapability {
    /// 本后端 `flush` `Ok` 达到的耐久档（下界承诺；恒定，见 trait 文档）。
    fn durability(&self) -> DurabilityLevel;
}
