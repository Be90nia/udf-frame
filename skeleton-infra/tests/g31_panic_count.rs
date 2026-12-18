//! G31-D2（issue#307）：panic count 的 **per-crate linked instance** 口径验证。
//!
//! `skeleton_infra::embedded_event_panic_count()` 只统计 **infra 侧** callsites
//! 的订阅者 panic；`udf_std_ext::embedded_event_panic_count()` 是另一个累计值
//! ——两个计数器不共享 static，任一 accessor 都**不是**跨 crate 进程聚合
//! （文档口径修正归审计方正文待同步清单；本测试是口径的运行证据）。
//!
//! 触发方式：线程局部 `with_default` 挂一个 event 即 panic 的最小 subscriber，
//! 走 shutdown 域编排（infra 侧无条件编译的埋点域）；panic 被宏的
//! catch_unwind 边界吸收（业务返回值不变、进程不炸），计数 +1。
#![cfg(feature = "log-embed")]

/// event 到达即 panic 的 subscriber（触发宏内 catch_unwind → 计数路径）。
#[derive(Clone)]
struct PanickySubscriber;

impl tracing::Subscriber for PanickySubscriber {
    fn enabled(&self, _meta: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _attrs: &tracing::span::Attributes<'_>) -> tracing::Id {
        tracing::Id::from_u64(1)
    }
    fn record(&self, _span: &tracing::Id, _values: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _span: &tracing::Id, _follows: &tracing::Id) {}
    fn event(&self, _event: &tracing::Event<'_>) {
        panic!("注入：订阅者 panic（应在宏边界被吞）");
    }
    fn enter(&self, _span: &tracing::Id) {}
    fn exit(&self, _span: &tracing::Id) {}
}

#[test]
fn infra_panic_count_is_per_crate_linked_instance() {
    let infra_before = skeleton_infra::embedded_event_panic_count();
    #[cfg(feature = "log-embed-all")]
    let std_ext_before = std_ext::embedded_event_panic_count();

    let dispatch = tracing::Dispatch::new(PanickySubscriber);
    // 单一测试函数内顺序完成两段断言（进程级计数对并行邻居只增不减：
    // infra 侧用方向性断言；std-ext 侧同进程内无事件源 ⇒ 严格相等）。
    tracing::dispatcher::with_default(&dispatch, || {
        let coordinator = skeleton_infra::shutdown::ShutdownCoordinator::new();
        coordinator.register("probe", || {}).expect("注册");
        let report = coordinator.shutdown();
        assert!(
            report.is_clean(),
            "panic containment：订阅者 panic 不得改变业务返回值"
        );
    });

    let infra_after = skeleton_infra::embedded_event_panic_count();
    assert!(
        infra_after > infra_before,
        "infra 事件订阅 panic 应计入 infra 的 per-crate 计数（{infra_before} → {infra_after}）"
    );

    #[cfg(feature = "log-embed-all")]
    {
        let std_ext_after = std_ext::embedded_event_panic_count();
        assert_eq!(
            std_ext_before, std_ext_after,
            "per-crate 口径：infra 侧事件的 panic 不得计入 std-ext 计数器（不共享 static）"
        );
    }
}
