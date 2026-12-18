//! G02（issue#279）skeleton 侧：[`EffectWriter`] 只写视图与 checked credit 记账。
//!
//! 能力隔离的 compile-fail 证据在 [`EffectWriter`] 类型 doctest（外部 crate
//! 视角，7 个控制面方法逐项 E0599）；本文件钉运行时行为面：
//!
//! 1. **writer 语义 = 底层 [`EffectBuf`] 语义**（委派零漂移：写入序、到界即拒、
//!    批量选路两臂同判）。
//! 2. **溢出 latch 经 writer 单调**：超限置位后继续写不增长、不复位；框架
//!    `clear` 是唯一复位路径。
//! 3. **release_staging saturating**：异常归还量不 wrap、不 panic（fail-safe
//!    账本）；不限额度臂语义不变。
//! 4. **lease 不可超额归还**：outstanding 耗尽后重复 `release_one` 不得把父
//!    额度还超原上限；超额 `release_unused` 在 debug 面 assert 红（typed
//!    fail-closed 护栏），release 构建走 clamp。

use skeleton::{Effect, EffectBuf, EffectWriter, SinkLease};
use std::panic::{AssertUnwindSafe, catch_unwind};

fn emit_batch(count: u8) -> Vec<Effect<u8>> {
    (0..count).map(Effect::Emit).collect()
}

/// ① 委派零漂移：同一 cap、同一写入序列，writer 视图与直连写入在条数、
/// latch、转发序上逐项一致（含 ≥16 的批量选路臂）。
/// 判别：writer 若自行改写额度裁决（例如绕过逐条硬界）即红。
#[test]
fn writer_push_and_batch_match_direct_buf_semantics() {
    let mut via_writer = EffectBuf::new();
    via_writer.set_effect_cap(3);
    let mut direct = EffectBuf::new();
    direct.set_effect_cap(3);

    {
        let mut w = EffectWriter::from(&mut via_writer);
        w.push(Effect::Emit(9));
        w.push_batch(emit_batch(4)); // [0,1,2,3]
    }

    direct.push(Effect::Emit(9));
    direct.push_batch(emit_batch(4));

    assert_eq!(via_writer.len(), direct.len(), "委派不改变额度裁决");
    assert_eq!(
        via_writer.overflowed(),
        direct.overflowed(),
        "latch 判定一致"
    );
    assert_eq!(via_writer.len(), 3, "cap=3：第 4 条起不入缓冲");
    assert!(via_writer.overflowed());
    for (i, expect) in [9u8, 0, 1].into_iter().enumerate() {
        assert!(
            matches!(via_writer.pop_front(), Some(Effect::Emit(e)) if e == expect),
            "写入序 = 转发序（第 {i} 条）"
        );
        assert!(matches!(direct.pop_front(), Some(Effect::Emit(e)) if e == expect));
    }

    // 批量选路的大批臂（size_hint ≥ SMALL_BATCH ⇒ 快照/reserve 路径）同判。
    let mut via_writer_large = EffectBuf::new();
    via_writer_large.set_effect_cap(10);
    let mut direct_large = EffectBuf::new();
    direct_large.set_effect_cap(10);
    {
        let mut w = EffectWriter::from(&mut via_writer_large);
        w.push_batch(emit_batch(40));
    }
    direct_large.push_batch(emit_batch(40));
    assert_eq!(via_writer_large.len(), 10, "大批臂同样在 cap 处截断");
    assert_eq!(via_writer_large.len(), direct_large.len());
    assert_eq!(
        via_writer_large.overflowed(),
        direct_large.overflowed(),
        "大批臂超量同样置 latch"
    );
}

/// ② latch 单调：经 writer 超限置位后，继续写（单条+批量）不增长、不复位；
/// 框架 `clear` 是唯一复位路径（复位后写入视图照常可用）。
/// 判别：若 writer 侧存在任何复位/清空通道，最终读侧 assert 即红。
#[test]
fn overflow_latch_is_monotonic_through_writer_and_framework_reset_only() {
    let mut buf: EffectBuf<u8> = EffectBuf::new();
    buf.set_effect_cap(1);
    {
        let mut w = EffectWriter::from(&mut buf);
        w.push(Effect::Emit(1));
        w.push(Effect::Emit(2)); // 到界：本条不入缓冲，latch 置位
        w.push(Effect::Emit(3)); // 溢出后继续写：不增长
        w.push_batch(emit_batch(8)); // 溢出后批量：短路
    }
    assert_eq!(buf.len(), 1, "溢出后写入不增长条数");
    assert!(
        buf.overflowed(),
        "writer 无复位入口（compile-fail 已证），latch 保持"
    );
    // 框架复位是唯一路径（权威侧；reducer 视图不可达）。
    buf.clear();
    assert!(!buf.overflowed());
    {
        let mut w2 = EffectWriter::from(&mut buf);
        w2.push(Effect::Emit(9));
    }
    assert_eq!(buf.len(), 1, "复位后写入视图照常可用");
}

/// ③ release_staging checked 记账：异常大的归还量 saturating——不 wrap 成小
/// 值、debug 下不 panic；不限额度臂借出/归还语义不变。
/// 判别：把 saturating_add 退回 `cap + n`（debug 下 usize::MAX 溢出 panic、
/// release 下 wrap 成小值）即红。
#[test]
fn release_staging_is_saturating_and_never_wraps() {
    let mut buf: EffectBuf<u8> = EffectBuf::new();
    buf.set_effect_cap(5);
    assert_eq!(buf.reserve_staging(3), 3, "有限额度按 min(剩余, want) 借出");
    assert_eq!(buf.remaining_limit(), Some(2), "借出后额度收缩");
    buf.release_staging(usize::MAX);
    assert_eq!(
        buf.remaining_limit(),
        Some(usize::MAX),
        "saturating 上界：无 wrap 回小值（预算账本不被异常归还量破坏）"
    );

    let mut unbounded: EffectBuf<u8> = EffectBuf::new();
    assert_eq!(unbounded.reserve_staging(7), 7, "不限额度借出恒等于 want");
    unbounded.release_staging(usize::MAX);
    assert_eq!(unbounded.remaining_limit(), None, "不限额度臂语义不变");
}

/// ④ credit 三禁（不可超额/不可重复/不可溢出）的 lease 侧 typed fail-closed：
/// outstanding 耗尽后重复 `release_one` 不再把父额度还超原上限；超额
/// `release_unused` debug 面 assert 红（护栏在位），release 构建按 clamp
/// 静默收口；Drop 精确恢复原上限。
/// 判别：把 `release_one` 的 saturating_sub 退回普通减法（debug 下 0-1 panic）
/// 或把 `release_unused` 的 clamp/assert 拆掉即红。
#[test]
fn lease_cannot_over_release_credits_beyond_original() {
    let mut root: EffectBuf<u8> = EffectBuf::new();
    root.set_effect_cap(4);
    let mut lease = SinkLease::upto(&mut root, 2);
    lease.release_one();
    lease.release_one();
    lease.release_one(); // outstanding 已空：saturating，不得负账本
    assert_eq!(
        lease.sink().remaining_limit(),
        Some(4),
        "耗尽后重复归还不超还原上限"
    );
    let misuse = catch_unwind(AssertUnwindSafe(|| lease.release_unused(5)));
    assert!(
        misuse.is_err(),
        "超额 release_unused 必须 debug-assert 红（typed fail-closed 护栏在位）"
    );
    drop(lease);
    assert_eq!(root.remaining_limit(), Some(4), "Drop 后精确恢复原上限");
}
