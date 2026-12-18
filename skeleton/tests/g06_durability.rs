//! G06 耐久 capability 契约回归（issue#282 D06-2）。
//!
//! 契约层 conformance：档词表单调序、消费方启动门槛（typed 比较，非布尔）、
//! 无持久位后端的 typed 拒绝与最低档报告、复制档的报告前提。

use skeleton::journal_durability::{DurabilityCapability, DurabilityLevel};
use skeleton::{FlushUnsupported, JournalPort, Restore};

/// 内存账本：进程内可见档 + flush typed 拒绝（不静默谎报持久）。
struct MemJournal;

/// 掉电档文件账本（声明形状；平台可达档归实现方能力矩阵）。
struct SyncedFileJournal;

/// 远端副本账本：按冻结决策③，报告前提 = 同时满足本地掉电档。
struct ReplicatedJournal;

impl DurabilityCapability for MemJournal {
    fn durability(&self) -> DurabilityLevel {
        DurabilityLevel::ProcessVisible
    }
}

impl DurabilityCapability for SyncedFileJournal {
    fn durability(&self) -> DurabilityLevel {
        DurabilityLevel::PowerLoss
    }
}

impl DurabilityCapability for ReplicatedJournal {
    fn durability(&self) -> DurabilityLevel {
        DurabilityLevel::RemoteReplicated
    }
}

impl JournalPort<String> for MemJournal {
    type State = u64;
    type Err = FlushUnsupported;
    fn append(&mut self, _: &String) -> Result<(), FlushUnsupported> {
        Ok(())
    }
    fn flush(&mut self) -> Result<(), FlushUnsupported> {
        Err(FlushUnsupported)
    }
    fn persist_snapshot(&mut self, _: &u64) -> Result<(), FlushUnsupported> {
        Ok(())
    }
    fn restore(&self) -> Result<Restore<String, u64>, FlushUnsupported> {
        Ok(Restore::Empty)
    }
}

fn require_at_least<J: DurabilityCapability>(
    journal: &J,
    needed: DurabilityLevel,
) -> Result<DurabilityLevel, (DurabilityLevel, DurabilityLevel)> {
    let actual = journal.durability();
    if actual >= needed {
        Ok(actual)
    } else {
        Err((actual, needed))
    }
}

#[test]
fn levels_are_totally_ordered_by_increasing_guarantee() {
    let order = [
        DurabilityLevel::ProcessVisible,
        DurabilityLevel::ProcessCrash,
        DurabilityLevel::OsCrash,
        DurabilityLevel::PowerLoss,
        DurabilityLevel::RemoteReplicated,
    ];
    for (lower, higher) in order.iter().zip(order.iter().skip(1)) {
        assert!(lower < higher, "{lower:?} 应弱于 {higher:?}");
        assert!(*lower <= *higher);
    }
}

#[test]
fn consumer_startup_gate_rejects_under_capable_backend() {
    // 「至少进程崩溃档」的接入门槛：内存账本显式拒绝，不静默降级。
    assert!(require_at_least(&SyncedFileJournal, DurabilityLevel::ProcessCrash).is_ok());
    let err = require_at_least(&MemJournal, DurabilityLevel::ProcessCrash).unwrap_err();
    assert_eq!(
        err,
        (
            DurabilityLevel::ProcessVisible,
            DurabilityLevel::ProcessCrash
        )
    );
}

#[test]
fn replicated_implies_local_power_loss_per_freeze_rule() {
    // 冻结决策③：RemoteReplicated 报告前提是本地掉电档 ⇒ 比较序成立。
    assert!(ReplicatedJournal.durability() >= DurabilityLevel::PowerLoss);
    assert_eq!(
        require_at_least(&ReplicatedJournal, DurabilityLevel::RemoteReplicated),
        Ok(DurabilityLevel::RemoteReplicated)
    );
}

#[test]
fn no_persist_backend_pairs_typed_flush_refusal_with_lowest_level() {
    // 模块文档冻结决策④：typed 拒绝优于 Ok 静默谎报；capability 如实报最低档。
    let mut j = MemJournal;
    assert_eq!(j.flush(), Err(FlushUnsupported));
    assert_eq!(
        <MemJournal as DurabilityCapability>::durability(&j),
        DurabilityLevel::ProcessVisible
    );
}

#[test]
fn downstream_gate_match_carries_wildcard_arm() {
    // 下游 crate 视角：#[non_exhaustive] 词表的 match 必须带通配臂。
    let describe = |level: DurabilityLevel| match level {
        DurabilityLevel::ProcessVisible => "volatile",
        DurabilityLevel::ProcessCrash => "process",
        DurabilityLevel::OsCrash => "os",
        DurabilityLevel::PowerLoss => "power",
        DurabilityLevel::RemoteReplicated => "replicated",
        _ => "future level",
    };
    assert_eq!(describe(SyncedFileJournal.durability()), "power");
}
