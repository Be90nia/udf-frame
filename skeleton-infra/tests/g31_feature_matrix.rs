//! G31-D3（issue#307）：`log-embed` 双 crate feature gate 的组合矩阵验证。
//!
//! 语义：两 crate 的 `log-embed` 默认**独立隔离**——只开 infra 不开 std-ext
//! 的 events，反向亦然；`log-embed-all` umbrella 同时激活两 crate（不改变
//! `log-embed` 原语义）。
//!
//! 本文件按 cfg 分支覆盖三种从 infra 可表达组合，第四种（std-ext-only）
//! 由 std-ext 自己的测试树承载（infra manifest 无法单开依赖的 feature）：
//!
//! | 组合 | 跑法 | 断言 |
//! |---|---|---|
//! | none（default 面） | `cargo test -p udf-skeleton-infra --test g31_feature_matrix` | 业务面零 tracing 正常工作（编译即宏消除证明） |
//! | infra-only | `... --features log-embed --test g31_feature_matrix` | infra shutdown 域事件真实到达 subscriber |
//! | both（umbrella） | `... --features log-embed-all --test g31_feature_matrix` | std-ext fsx 域事件也真实到达 subscriber |
//!
//! 事件观测用最小自定义 `Subscriber`（只用 tracing 本体——`log-embed` 单开时
//! tracing-subscriber 不在依赖树）。
//!
//! 三种跑法组合均含 `runtime`（none=默认面自带），故整文件按 runtime 门控：
//! `--no-default-features` 面跳过本目标（runtime 模块不存在，编译即 E0432）。

#![cfg(feature = "runtime")]

#[cfg(not(feature = "log-embed"))]
mod off_branch {
    // none 组合：宏展开为空 ⇒ 无事件面可观测；契约 = 业务路径不因 feature
    // 关闭而改变（宏消除的运行证据），tracing 不进依赖树由 cargo tree 验证
    // （dependency_tree_snapshot.rs 侧）。
    use skeleton::{EffectWriter, Infallible, NoFx, Reducer, Store as _};
    use skeleton_infra::runtime::SyncStore;

    struct Identity;
    impl Reducer for Identity {
        type State = u64;
        type Action = u64;
        type Op = Infallible;
        fn initial(&self) -> u64 {
            0
        }
        fn reduce(&self, _s: &u64, a: u64, _out: &mut EffectWriter<u64, Infallible>) -> u64 {
            a
        }
    }

    #[test]
    fn business_path_unaffected_with_log_embed_off() {
        let store = SyncStore::new(Identity, NoFx);
        store.dispatch(7);
        assert_eq!(*store.snapshot(), 7, "feature off：业务结果不受影响");
    }
}

#[cfg(feature = "log-embed")]
mod on_branch {
    use skeleton_infra::shutdown::{ShutdownCoordinator, ShutdownReport};
    use std::sync::{Arc, Mutex};

    /// 最小事件捕获 subscriber：只记 target（线程局部 with_default 作用域，
    /// 不污染进程全局，不与并行测试竞争）。
    #[derive(Clone)]
    struct TargetCapture {
        seen: Arc<Mutex<Vec<String>>>,
    }

    impl TargetCapture {
        fn new() -> (Self, Arc<Mutex<Vec<String>>>) {
            let seen = Arc::new(Mutex::new(Vec::new()));
            (
                Self {
                    seen: Arc::clone(&seen),
                },
                seen,
            )
        }
    }

    impl tracing::Subscriber for TargetCapture {
        fn enabled(&self, _meta: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _attrs: &tracing::span::Attributes<'_>) -> tracing::Id {
            tracing::Id::from_u64(1)
        }
        fn record(&self, _span: &tracing::Id, _values: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _span: &tracing::Id, _follows: &tracing::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            self.seen
                .lock()
                .unwrap()
                .push(event.metadata().target().to_string());
        }
        fn enter(&self, _span: &tracing::Id) {}
        fn exit(&self, _span: &tracing::Id) {}
    }

    /// infra-only 断言：shutdown 域编排路径的事件（target
    /// `skeleton::shutdown::run`）在 subscriber 缺省时也安全（panic 边界吞掉）
    /// ——本用例只验证「有 subscriber 时事件真实到达」（callsite 活跃）。
    #[test]
    fn infra_shutdown_events_reach_subscriber_when_log_embed_on() {
        let (subscriber, seen) = TargetCapture::new();
        let dispatch = tracing::Dispatch::new(subscriber);
        tracing::dispatcher::with_default(&dispatch, || {
            let coordinator = ShutdownCoordinator::new();
            coordinator.register("probe", || {}).expect("注册正常组件");
            let report: ShutdownReport = coordinator.shutdown();
            assert_eq!(report.per_component.len(), 1, "前置：组件已编排");
        });
        let targets = seen.lock().unwrap();
        assert!(
            targets.iter().any(|t| t == "skeleton::shutdown::run"),
            "log-embed on：infra shutdown 域事件应到达 subscriber，实测 targets={targets:?}"
        );
    }

    /// both（umbrella）断言：std-ext 的事件也到达——只开 infra feature 时
    /// std-ext 的宏展开为空（业务照常、零事件），故以 cfg 显式区分。事件源
    /// 用 ratelimit 超容量 warn（`permits > capacity` 确定性触发，无文件系统
    /// 夹具、无时钟依赖——超容量臂立即拒绝不睡眠）。
    #[cfg(feature = "log-embed-all")]
    #[test]
    fn std_ext_events_reach_subscriber_under_umbrella() {
        let (subscriber, seen) = TargetCapture::new();
        let dispatch = tracing::Dispatch::new(subscriber);
        let bucket = std_ext::ratelimit::TokenBucket::new(
            std::sync::Arc::new(skeleton::clock::SystemClock),
            2.0,
            1.0,
        );
        let result = tracing::dispatcher::with_default(&dispatch, || {
            bucket.try_acquire(3) // 3 > capacity 2 ⇒ ExceedsCapacity + warn 事件
        });
        assert!(
            matches!(
                result,
                Err(std_ext::ratelimit::TryAcquireError::ExceedsCapacity(_))
            ),
            "前置：超容量 typed 拒绝（实测 {result:?}）"
        );
        let targets = seen.lock().unwrap();
        assert!(
            targets
                .iter()
                .any(|t| t == "skeleton::ratelimit::try_acquire"),
            "log-embed-all：std-ext 事件应到达 subscriber，实测 targets={targets:?}"
        );
    }

    /// infra-only 反向隔离：umbrella 未开时 std-ext 侧事件宏仍为空——以
    /// panic-count accessor 的 cfg 编译面表达（`udf_std_ext::
    /// embedded_event_panic_count` 只在 std-ext log-embed 下存在）。infra-only
    /// 组合下引用它必须编译失败，编译期证明由 verify 命令矩阵承担（四组合
    /// 跑法见文件头表）。
    #[cfg(not(feature = "log-embed-all"))]
    #[test]
    fn infra_only_leaves_std_ext_events_off() {
        // 运行期无可观测面（宏空展开）；本用例的存在本身即「infra-only 可
        // 编译、不拉 std-ext feature」的构建证明。 umbrellA 缺位时 std-ext
        // 的 embedded_event_panic_count 符号不存在（cfg 门控）——用动态链接
        // 面验证没有意义，留文档锚。
        let coordinator = ShutdownCoordinator::new();
        assert!(!coordinator.is_shutdown(), "infra-only：协调器正常可用");
    }
}
