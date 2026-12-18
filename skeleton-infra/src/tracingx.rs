//! 骨架审计事件流 → tracing 桥。
//!
//! 核心零原生输出、宿主无库内 hook/span 可挂——收口形态：核心出审计事件流
//! （[`crate::runtime::SyncStore::subscribe_events`]），本桥一行接线把投递到的
//! 审计事件转 `tracing::event!`（target `skeleton::audit`，INFO 级）。上游实时
//! 回调已升级为**串行派发**（issue#65 主路线①）：并发发射窗内的事件入队补投
//! 而非跳过，故桥**不再有「并发窗内未进回调」的缺口**；仍存的丢弃面只有
//! 有界待投递 FIFO 溢出（计入 [`SyncStore::audit_delivery_drops`]，与环溢出
//! 分账）与环溢出（历史侧，证据=`seq` 空洞）——权威历史见
//! `SyncStore::take_events`（**订阅者成功写出 ≠ 上游无丢失**——桥不替代
//! 取证口径）。核心
//! crate 保持零依赖：桥在本层持 tracing 依赖（feature 门控，tokio/log 先例形态）；
//! 审计值面在本 crate `audit` 域，实现走 `runtime::SyncStore`。
//!
//! # Examples
//!
//! ```
//! use skeleton::{EffectBuf, EffectWriter, Infallible, NoFx, Reducer, Store as _};
//! use skeleton_infra::runtime::SyncStore;
//! use skeleton_infra::tracingx;
//!
//! struct Step;
//! impl Reducer for Step {
//!     type State = u32;
//!     type Action = u32;
//!     type Op = Infallible;
//!     fn initial(&self) -> u32 { 0 }
//!     fn reduce(&self, s: &u32, _a: u32, _o: &mut EffectWriter<u32>) -> u32 { s + 1 }
//! }
//!
//! let store = SyncStore::new(Step, NoFx);
//! let _ticket = tracingx::bridge_events_to_tracing(&store, 64);
//! store.dispatch(1); // → tracing::event!（target "skeleton::audit"）
//! # store.close();
//! ```

use crate::audit::{AuditEvent, AuditEventKind, AuditTicket};
use crate::runtime::SyncStore;

/// 把 `store` 的审计事件流桥接到 tracing：每个投递到的事件一条
/// `tracing::event!`（target `skeleton::audit`，INFO 级），字段 `seq`（单调
/// 序号）/ `kind`（生命周期节点名）/ `depth`（仅 Enqueued 事件携带回灌深度）。
/// **上游已升级为串行派发**（issue#65 主路线①）：并发发射窗内的事件**入队补投**
/// 而非跳过，故桥**不再有「并发窗内未进回调」的缺口**；仍存的丢弃面只有有界
/// 待投递 FIFO 溢出（计入 [`SyncStore::audit_delivery_drops`]，与环溢出分账）
/// 与环溢出（历史侧，证据=`seq` 空洞）——完整性取证走 `take_events`
/// （见 [`SyncStore::subscribe_events`] 的回调契约）。
/// `capacity` 语义同 [`SyncStore::subscribe_events`]；返回票据 Drop =
/// 停桥（零开销恢复）。
///
/// 性能锚（2026-10-16 批 C 定性，release/std Instant 粗测，详见
/// 批 C 性能锚（本地留存，未入库））：订阅态 dispatch 全含 ~142ns（无订阅
/// ~77）中，订阅分发本体 ~63-72ns、本桥净转译 ~10ns/事件（八分支 match +
/// `event!` 兴趣缓存，无订阅者零输出面）、有订阅者实收再 +~11ns（计数订阅
/// 者字段记录下限，全含 ~21ns）——桥常挂的成本集中在宿主订阅者本体。
pub fn bridge_events_to_tracing<
    S: Clone + Send + Sync + 'static,
    A: Send + 'static,
    Op: Send + 'static,
>(
    store: &SyncStore<S, A, Op>,
    capacity: usize,
) -> AuditTicket {
    store.subscribe_events(capacity, emit)
}

/// `effect_kind` 字段的 canonical spelling 包装：Debug 直书字面量（fmt 对
/// `?值` 原样打印，无引号——与旧 `?EffectKind` 输出逐字节一致），拼写不随
/// 上游 `Debug` derive 漂移（G42 字段协议稳定性）。
struct CanonicalKind(&'static str);

impl std::fmt::Debug for CanonicalKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
fn emit(event: &AuditEvent) {
    let seq = event.seq;
    match event.kind {
        AuditEventKind::Enqueued { feedback_depth } => {
            let kind = "enqueued";
            let depth = feedback_depth;
            tracing::event!(target: "skeleton::audit", tracing::Level::INFO, seq, kind, depth);
        }
        AuditEventKind::Reduced => {
            let kind = "reduced";
            tracing::event!(target: "skeleton::audit", tracing::Level::INFO, seq, kind);
        }
        AuditEventKind::ReducerInterrupted => {
            let kind = "reducer_interrupted";
            tracing::event!(target: "skeleton::audit", tracing::Level::INFO, seq, kind);
        }
        AuditEventKind::EffectForwarded => {
            let kind = "effect_forwarded";
            tracing::event!(target: "skeleton::audit", tracing::Level::INFO, seq, kind);
        }
        AuditEventKind::EffectInterrupted {
            dispatch_action_seq,
            origin_action_seq,
            effect_index,
            effect_kind,
            effect_id,
        } => {
            let kind = "effect_interrupted";
            // 效果身份四字段与 `AuditEvent` 同源同值（issue#48）：消费方据此
            // 定位「哪一个效果 + 来自哪个 action」。`effect_kind` 的 canonical
            // spelling 用显式字面量钉死（G42：不随 Rust Debug 重命名漂移；新增
            // 种类 = schema/golden 同步点，`unknown` 是响亮的失约标记），渲染走
            // Debug 直书包装（fmt 对 ?值 原样打印，与旧 `?EffectKind` 输出逐字节
            // 一致）；`effect_id` 取 `EffectId::get()` 的数值形态（`None` 时为
            // `None`，可判读）。
            let effect_kind = CanonicalKind(match effect_kind {
                skeleton::EffectKind::Run => "Run",
                skeleton::EffectKind::Cancel => "Cancel",
                _ => "unknown",
            });
            let effect_id = effect_id.map(|id| id.get());
            tracing::event!(
                target: "skeleton::audit",
                tracing::Level::INFO,
                seq,
                kind,
                dispatch_action_seq,
                origin_action_seq,
                effect_index,
                effect_kind = ?effect_kind,
                effect_id = ?effect_id,
            );
        }
        AuditEventKind::Notified => {
            let kind = "notified";
            tracing::event!(target: "skeleton::audit", tracing::Level::INFO, seq, kind);
        }
        AuditEventKind::Rejected => {
            let kind = "rejected";
            tracing::event!(target: "skeleton::audit", tracing::Level::INFO, seq, kind);
        }
        AuditEventKind::FeedbackBudgetExceeded => {
            let kind = "feedback_budget_exceeded";
            tracing::event!(target: "skeleton::audit", tracing::Level::INFO, seq, kind);
        }
        AuditEventKind::SegmentEffectOverflow => {
            let kind = "segment_effect_overflow";
            tracing::event!(target: "skeleton::audit", tracing::Level::INFO, seq, kind);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::SyncStore as Store;
    use skeleton::{
        ActionSender, Effect, EffectRuntime, EffectWriter, Infallible, NoFx, Reducer, Store as _,
    };
    use std::sync::{Arc, Mutex};

    enum Tick {
        Tick,
    }

    struct Step;

    impl Reducer for Step {
        type State = u64;
        type Action = Tick;
        type Op = Infallible;
        fn initial(&self) -> u64 {
            0
        }
        fn reduce(&self, s: &u64, _: Tick, _o: &mut EffectWriter<Tick>) -> u64 {
            s + 1
        }
    }

    /// fmt 订阅者写捕集器：共享内存缓冲收原始输出（本测试单线程写）。
    #[derive(Clone)]
    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Capture {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            // 偏差申报：tracing-subscriber 生态件锁形态，本 crate 零新依赖纪律下
            // 不可换无锁写；测试专件，锁竞争不存在。
            self.0
                .lock()
                .expect("capture buffer lock")
                .extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl tracing_subscriber::fmt::MakeWriter<'_> for Capture {
        type Writer = Capture;
        fn make_writer(&self) -> Self::Writer {
            self.clone()
        }
    }

    /// 桥的端到端实证：dispatch 一笔 → fmt 订阅者捕获的输出含 target、节点名、
    /// 深度与单调序号——「核心零原生输出」收口的证据。
    #[test]
    fn bridge_emits_lifecycle_events_to_tracing() {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(Capture(Arc::clone(&buf)))
            .finish();
        let store = Store::new(Step, NoFx);
        let ticket = bridge_events_to_tracing(&store, 64);
        tracing::subscriber::with_default(subscriber, || {
            store.dispatch(Tick::Tick);
        });
        drop(ticket); // 停桥，防测试间残留
        let out = String::from_utf8(buf.lock().expect("capture buffer lock").clone())
            .expect("fmt 输出恒 UTF-8");
        assert!(out.contains("skeleton::audit"), "target 必须可过滤：{out}");
        assert!(out.contains("kind=\"enqueued\""), "入队事件：{out}");
        assert!(out.contains("depth=0"), "外部流量深 0：{out}");
        assert!(out.contains("kind=\"reduced\""), "reduce 完成：{out}");
        assert!(out.contains("seq=1"), "单调序号入字段：{out}");
    }

    enum DrillOp {
        Run,
    }

    struct DrillFeature;

    impl Reducer for DrillFeature {
        type State = u32;
        type Action = Tick;
        type Op = DrillOp;
        fn initial(&self) -> u32 {
            0
        }
        fn reduce(&self, s: &u32, _: Tick, out: &mut EffectWriter<Tick, DrillOp>) -> u32 {
            out.push(Effect::Run {
                id: skeleton::EffectId::new(1),
                op: DrillOp::Run,
            });
            s + 1
        }
    }

    /// 解释器 panic 配方：Run 一到即 panic（传播面不由桥改变）。
    struct BoomFx;

    impl EffectRuntime<Tick, DrillOp> for BoomFx {
        fn run(&mut self, _: Effect<Tick, DrillOp>, _: &ActionSender<Tick>) {
            panic!("interpreter drill");
        }
    }

    /// 解释器 panic 路径的桥转译：EffectInterrupted 节点同样入 tracing，
    /// panic 本身照常传播（观测面禁改变被观测者）。
    #[test]
    fn bridge_emits_effect_interrupted_on_interpreter_panic() {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(Capture(Arc::clone(&buf)))
            .finish();
        let store = Store::new(DrillFeature, BoomFx);
        let _ticket = bridge_events_to_tracing(&store, 64);
        let panicked = tracing::subscriber::with_default(subscriber, || {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| store.dispatch(Tick::Tick)))
        })
        .is_err();
        assert!(panicked, "解释器 panic 必须照常传播（桥零吞）");
        let out = String::from_utf8(buf.lock().expect("capture buffer lock").clone())
            .expect("fmt 输出恒 UTF-8");
        assert!(
            out.contains("kind=\"effect_interrupted\""),
            "中断节点必须入桥：{out}"
        );
    }

    /// 空词表：Cancel 效果不携带 op（`Effect::Cancel { id }`），Op 仅作类型
    /// 参数存在。
    enum CancelOp {}

    struct CancelFeature;

    impl Reducer for CancelFeature {
        type State = u32;
        type Action = Tick;
        type Op = CancelOp;
        fn initial(&self) -> u32 {
            0
        }
        fn reduce(&self, s: &u32, _: Tick, out: &mut EffectWriter<Tick, CancelOp>) -> u32 {
            out.push(Effect::Cancel {
                id: skeleton::EffectId::new(7),
            });
            s + 1
        }
    }

    /// Cancel 效果的 panic 解释器（`BoomFx` 是 `DrillOp` 特化，不可复用）。
    struct BoomCancelFx;

    impl EffectRuntime<Tick, CancelOp> for BoomCancelFx {
        fn run(&mut self, _: Effect<Tick, CancelOp>, _: &ActionSender<Tick>) {
            panic!("interpreter drill");
        }
    }

    /// G42 golden（直打 `emit`，`AuditEvent` 为 crate 内值面）：`effect_kind`
    /// 与 `effect_id` 的 canonical 拼写逐字节钉死——Debug derive 改名/字段漂移
    /// 在此变红。`effect_id=None` 形态当前无公共触发面（现词表 Run/Cancel 恒带
    /// 句柄），由本测试先行钉住序列化词表。
    #[test]
    fn golden_effect_kind_and_effect_id_spellings() {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(Capture(Arc::clone(&buf)))
            .finish();
        let event = |effect_id: Option<u64>, run: bool| AuditEvent {
            seq: 1,
            kind: AuditEventKind::EffectInterrupted {
                dispatch_action_seq: 1,
                origin_action_seq: 1,
                effect_index: 0,
                effect_kind: if run {
                    skeleton::EffectKind::Run
                } else {
                    skeleton::EffectKind::Cancel
                },
                effect_id: effect_id.map(skeleton::EffectId::new),
            },
        };
        tracing::subscriber::with_default(subscriber, || {
            emit(&event(None, true));
            emit(&event(Some(5), false));
        });
        let out = String::from_utf8(buf.lock().expect("capture buffer lock").clone())
            .expect("fmt 输出恒 UTF-8");
        assert!(out.contains("effect_kind=Run"), "Run 拼写：{out}");
        assert!(out.contains("effect_kind=Cancel"), "Cancel 拼写：{out}");
        assert!(out.contains("effect_id=None"), "None 拼写：{out}");
        assert!(out.contains("effect_id=Some(5)"), "Some 拼写：{out}");
    }

    /// G42 golden（真实 dispatch，Run 形态）：身份四字段 + seq 完整取值表。
    /// 数值由单 store 单 action 确定性推出（Enqueued=1/Reduced=2/中断=3，
    /// `effect_index` 0 起）；运行时序变化须有意识地同步本表（schema 纪律）。
    #[test]
    fn golden_effect_interrupted_run_fields_via_dispatch() {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(Capture(Arc::clone(&buf)))
            .finish();
        let store = Store::new(DrillFeature, BoomFx);
        let _ticket = bridge_events_to_tracing(&store, 64);
        let panicked = tracing::subscriber::with_default(subscriber, || {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| store.dispatch(Tick::Tick)))
        })
        .is_err();
        assert!(panicked, "解释器 panic 必须照常传播（桥零吞）");
        let out = String::from_utf8(buf.lock().expect("capture buffer lock").clone())
            .expect("fmt 输出恒 UTF-8");
        for field in [
            "seq=3",
            "kind=\"effect_interrupted\"",
            "dispatch_action_seq=0",
            "origin_action_seq=0",
            "effect_index=0",
            "effect_kind=Run",
            "effect_id=Some(1)",
        ] {
            assert!(
                out.contains(field),
                "身份字段 golden 失约：{field:?} 于 {out}"
            );
        }
    }

    /// G42 golden（真实 dispatch，Cancel 形态）：`Effect::Cancel` 同经解释器
    /// 中断路径，`effect_kind=Cancel` + 句柄数值入字段。
    #[test]
    fn golden_effect_interrupted_cancel_fields_via_dispatch() {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(Capture(Arc::clone(&buf)))
            .finish();
        let store = Store::new(CancelFeature, BoomCancelFx);
        let _ticket = bridge_events_to_tracing(&store, 64);
        let panicked = tracing::subscriber::with_default(subscriber, || {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| store.dispatch(Tick::Tick)))
        })
        .is_err();
        assert!(panicked, "解释器 panic 必须照常传播（桥零吞）");
        let out = String::from_utf8(buf.lock().expect("capture buffer lock").clone())
            .expect("fmt 输出恒 UTF-8");
        for field in [
            "seq=3",
            "kind=\"effect_interrupted\"",
            "dispatch_action_seq=0",
            "origin_action_seq=0",
            "effect_index=0",
            "effect_kind=Cancel",
            "effect_id=Some(7)",
        ] {
            assert!(
                out.contains(field),
                "身份字段 golden 失约：{field:?} 于 {out}"
            );
        }
    }
}
