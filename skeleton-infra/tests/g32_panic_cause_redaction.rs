#![cfg(feature = "runtime")]
//! G32-D13（issue#308 追加审计）：订阅回调 panic 成因的默认脱敏与 opt-in
//! redactor 契约（secret-like 载荷实测）。
//!
//! - **默认面**：字符串 payload 原文不落任何存储面——成因读侧只给静态类别
//!   `string panic payload (redacted)`；token/路径/卡号类 secret-like 载荷逐
//!   片段不可回收（截断 ≠ 脱敏）。
//! - **opt-in**：[`SyncStore::set_subscriber_panic_redactor`] 后字符串载荷经
//!   映射留存，200 字符截断恒生效；映射在摘除路径**锁外**调用且自带 panic
//!   边界（映射 panic = 该次回落静态类别，不毒化摘除、不上浮）；置回 `None`
//!   即关闭原文留存。
//! - **非字符串载荷**：不经映射，恒为占位说明（与 redactor 开关无关）。
//!
//! 三条摘除路径同一纪律：跨线程订阅与本地订阅在本文件实测；异步投递口
//! （`subscribe_notify`）的默认类别由 `async_notify.rs` 的契约测试钉住。
//! 捕获 ≠ 静音：panic 边界吞掉订阅 panic 时 panic hook 仍向 stderr 打印
//! （宿主自装 hook 才能静默）——测试输出噪音属预期。

use skeleton::{EffectWriter, Infallible, NoFx, Reducer, Store as _};
use skeleton_infra::runtime::SyncStore;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

struct Counter;

impl Reducer for Counter {
    type State = u32;
    type Action = u32;
    type Op = Infallible;
    fn initial(&self) -> u32 {
        0
    }
    fn reduce(&self, s: &u32, a: u32, _out: &mut EffectWriter<u32, Infallible>) -> u32 {
        s + a
    }
}

/// secret-like 默认脱敏：token/路径逐片段不可回收，只余静态类别标记。
#[test]
fn default_redaction_keeps_secret_payload_unrecoverable() {
    let store = SyncStore::new(Counter, NoFx);
    let secret = "Authorization: Bearer sk-live-9f8e7d6c /home/alice/tokens.db";
    let _poison = store.subscribe(move |_| panic!("{secret}"));
    store.dispatch(1);
    assert_eq!(store.subscriber_panics(), 1, "摘除留痕照常");
    let cause = store
        .subscriber_panic_last_cause()
        .expect("摘除必留成因（脱敏后）");
    assert!(
        cause.contains("(redacted)"),
        "默认面只给脱敏标记，实际: {cause}"
    );
    for fragment in ["Bearer", "sk-live", "alice", "tokens.db"] {
        assert!(
            !cause.contains(fragment),
            "secret 片段 {fragment:?} 不得出现在成因读侧，实际: {cause}"
        );
    }
}

/// 本地订阅路径同一默认脱敏（三条摘除路径之一）。
#[test]
fn local_subscription_defaults_to_redacted_category() {
    let store = SyncStore::new(Counter, NoFx);
    let _poison = store.subscribe_local(|_s: &u32| panic!("card 4111-1111-1111-1111"));
    store.dispatch(1);
    assert_eq!(store.subscriber_panics(), 1);
    let cause = store.subscriber_panic_last_cause().expect("本地路径同留痕");
    assert!(cause.contains("(redacted)"), "实际: {cause}");
    assert!(!cause.contains("4111"), "卡号片段不得留存，实际: {cause}");
}

/// opt-in redactor：字符串载荷经映射留存——映射输出可见，映射未覆盖的尾部
/// 不整体漏出。
#[test]
fn opt_in_redactor_retains_mapped_output_only() {
    let store = SyncStore::new(Counter, NoFx);
    store.set_subscriber_panic_redactor(Some(Arc::new(|raw: &str| {
        format!("len={} head={:?}", raw.len(), raw.get(..8).unwrap_or(raw))
    })));
    let _poison = store.subscribe(|_| panic!("secret-value-do-not-store"));
    store.dispatch(1);
    let cause = store
        .subscriber_panic_last_cause()
        .expect("opt-in 留映射结果");
    assert!(
        cause.contains("len=25") && cause.contains(r#"head="secret-v"#),
        "opt-in 后存映射输出，实际: {cause}"
    );
    assert!(
        !cause.contains("do-not-store"),
        "映射未覆盖的尾部不得整体漏出，实际: {cause}"
    );
}

/// opt-in 输出 200 字符截断恒生效（redactor 自己也不得突破上限）。
#[test]
fn opt_in_output_capped_at_200_chars() {
    let store = SyncStore::new(Counter, NoFx);
    store.set_subscriber_panic_redactor(Some(Arc::new(|raw: &str| {
        raw.chars().cycle().take(500).collect()
    })));
    let _poison = store.subscribe(|_| panic!("x"));
    store.dispatch(1);
    let cause = store.subscriber_panic_last_cause().expect("留痕");
    assert_eq!(
        cause.chars().count(),
        201,
        "200 字符 + 省略号（上限恒生效）"
    );
    assert!(
        cause.ends_with('…'),
        "截断以省略号收尾，实际尾字符: {:?}",
        cause.chars().last()
    );
}

/// redactor panic 边界：映射炸 = 该次回落静态类别，不毒化摘除、不上浮，
/// store 与存活订阅者照常。
#[test]
fn redactor_panic_falls_back_to_static_category() {
    let store = SyncStore::new(Counter, NoFx);
    store.set_subscriber_panic_redactor(Some(Arc::new(|_: &str| panic!("redactor bug"))));
    let healthy_hits = Arc::new(AtomicU64::new(0));
    let h = Arc::clone(&healthy_hits);
    let _poison = store.subscribe(move |_| {
        h.fetch_add(1, Ordering::Relaxed);
        panic!("payload-with-secret-token");
    });
    let _keep = store.subscribe(|_| {});
    store.dispatch(1);
    assert_eq!(store.subscriber_panics(), 1, "摘除计数照常");
    let cause = store
        .subscriber_panic_last_cause()
        .expect("redactor panic 也须留痕");
    assert_eq!(
        cause, "string panic payload (redacted) (redactor panicked)",
        "映射 panic 回落静态类别 + 标注（契约值）"
    );
    assert!(!cause.contains("secret-token"), "原文不得经回落路径漏出");
    store.dispatch(2);
    assert_eq!(healthy_hits.load(Ordering::Relaxed), 1, "毒订阅已摘除");
    assert_eq!(*store.snapshot(), 3, "业务状态不受 redactor panic 影响");
}

/// 非字符串载荷不经映射恒占位（redactor 开关无关）。
#[test]
fn non_string_payload_stays_placeholder_regardless_of_redactor() {
    let store = SyncStore::new(Counter, NoFx);
    store.set_subscriber_panic_redactor(Some(Arc::new(|raw: &str| raw.to_string())));
    let _poison = store.subscribe(|_| std::panic::panic_any(0xdead_u32));
    store.dispatch(1);
    assert_eq!(
        store.subscriber_panic_last_cause().as_deref(),
        Some("<non-string panic payload>"),
        "非字符串载荷恒占位（redactor 不适用）"
    );
}

/// 置回 `None` 即关闭原文留存：后续摘除回落默认脱敏。
#[test]
fn resetting_redactor_to_none_restores_default_redaction() {
    let store = SyncStore::new(Counter, NoFx);
    store.set_subscriber_panic_redactor(Some(Arc::new(|raw: &str| raw.to_string())));
    let _p1 = store.subscribe(|_| panic!("first-plaintext"));
    store.dispatch(1);
    assert!(
        store
            .subscriber_panic_last_cause()
            .as_deref()
            .is_some_and(|c| c.contains("first-plaintext")),
        "前置：opt-in 生效存映射原文"
    );
    store.set_subscriber_panic_redactor(None);
    let _p2 = store.subscribe(|_| panic!("second-plaintext"));
    store.dispatch(2);
    let cause = store.subscriber_panic_last_cause().expect("留痕");
    assert!(
        cause.contains("(redacted)"),
        "关闭后回落默认脱敏，实际: {cause}"
    );
    assert!(!cause.contains("second-plaintext"), "实际: {cause}");
}
