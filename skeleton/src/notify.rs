//! 异步（信号式）通知端口（ADR 0008）：**信号，不是事件流**。
//!
//! 与同步订阅档（[`crate::Store::subscribe`]，回调在 dispatch 线程同步执行）
//! 并存的第二档：登记面 [`Notify`] 收一个宿主实现的投递口 [`NotifySink`]，
//! 实现方在排空环内每拍只投递一个单调版本号——消费者见版本变化再拉取现态
//! （[`crate::Store::snapshot`]）。载荷状态化：信号非事件流（Android UI 架构
//! 指南的 M1 判据——UI 事件必须规约成状态）；版本号即水位：单调、跳跃可检出
//! （React `useSyncExternalStore` 的 M5 判据）——中间拍允许被合并，消费侧见
//! 版本跳跃即重取现态，绝不撕裂。
//!
//! # 语义要点
//!
//! - **版本号 = 状态代数**：仅在异步订阅在册的落位拍自增（无人订阅期间冻结、
//!   增减订不回退）；在册期间逐拍对应。参考实现从 1 起步。
//! - **O(1) 是宿主义务**：投递发生在实现方的排空环内，慢/阻塞的
//!   [`NotifySink::publish`] 实现会拖慢每一拍 dispatch——框架既不检测也无法阻止
//!   违约。要解耦重活（IO/渲染），投递口内自备通道/工作线程移出重活。
//! - **失败可见**：投递口 panic 由实现方捕获并摘除该口（fail-closed，同订阅
//!   回调 panic 纪律），计数与成因经实现方读侧可见（参考实现
//!   `SyncStore`：`subscriber_panics` / `subscriber_panic_last_cause` /
//!   `notify_published`）。闭门后登记照常、永不发信号（参考实现计入
//!   `subscriptions_after_close`）；store 提前 drop 后投递口随注册表消亡。
//! - **异步档不救同步档**：同步订阅者的耗时照常计入 dispatch；两档并存，
//!   实现方投递序为异步先行、同步随后（同步档内部既有顺序不动）。
//! - **投递序与退订窗口**：每拍在册投递口**全量投递、同拍同版本**（登记序
//!   遍历，无需公平轮转）。登记线性化点 = 实现方本拍的收集窗：其后完成的
//!   登记自**下一拍**起收信号（不补发——无人订阅期间版本冻结，见下）。
//!   票据 Drop 后不再开始新投递；**在途投递可在 Drop 返回后完成**（不承诺
//!   quiescent 退订，同 [`Subscription`] 注销纪律）。
//! - **消费侧防丢唤醒序**：**先登记、后取首帧快照**。反向顺序存在陈旧窗：
//!   订阅前最后一拍不产生信号（无人订阅期间版本冻结、不补发），其间提交的
//!   变化要等下一拍信号才被拉到——期间消费侧视图陈旧且版本比较不可检出。
//!   正序下快照之后的一切提交必有信号，丢唤醒窗口不存在。

use crate::Subscription;

/// 状态变更信号投递口：**宿主实现**。框架只调用，绝不在调用内执行用户重活。
///
/// [`Self::publish`] 的实现契约（宿主义务）：
///
/// - **O(1) 返回、非阻塞**：重活必须经自备通道/工作线程移出本调用；
/// - **允许合并**：同一版本多次投递可折叠为一次处理（版本号让合并可检出）；
/// - **panic 由框架捕获并摘除该投递口**（fail-closed）：摘除后不再收到任何
///   投递，计数与成因经实现方读侧可见。
///
/// # Examples
///
/// 合并式投递口：只记最新版本，消费线程按需拉取（真实宿主在此唤醒工作线程）：
///
/// ```
/// use skeleton::notify::NotifySink;
/// use std::sync::atomic::{AtomicU64, Ordering};
/// use std::sync::Arc;
///
/// #[derive(Clone)]
/// struct Latest(Arc<AtomicU64>);
///
/// impl NotifySink for Latest {
///     fn publish(&self, version: u64) {
///         self.0.store(version, Ordering::Relaxed); // 合并合法：只留最新水位
///     }
/// }
///
/// let sink = Latest(Arc::new(AtomicU64::new(0)));
/// sink.publish(3);
/// assert_eq!(sink.0.load(Ordering::Relaxed), 3);
/// ```
pub trait NotifySink: Send + Sync + 'static {
    /// 投递一次「状态已变」的信号。契约：O(1) 返回；允许合并；
    /// panic 由框架捕获并摘除该投递口（fail-closed）。
    fn publish(&self, version: u64);
}

/// 异步（信号式）通知端口：**实现方**实现。与 [`crate::Store`] 正交——
/// 「六方法即全契约」纪律不因此扩员（不进 `Store`，独立登记面）。
///
/// 版本号语义（实现方必须兑现）：单调水位、无人订阅期间冻结、增减订不回退、
/// 在册期间与落位拍一一对应。消费侧模式：见版本变化 → [`crate::Store::snapshot`]
/// 拉取现态；版本跳跃 = 中间拍被合并，重取即自愈（撕裂判定依据）。
///
/// # Examples
///
/// 裸调用返回值被 `#[must_use]` 拦截（票据 Drop = 注销，死订阅不可静默表达）：
///
/// ```compile_fail
/// # #![deny(unused_must_use)]
/// use skeleton::notify::{Notify, NotifySink};
/// use skeleton::Subscription;
///
/// struct Sink;
/// impl NotifySink for Sink {
///     fn publish(&self, _version: u64) {}
/// }
///
/// struct Toy;
/// impl Notify<u64> for Toy {
///     fn subscribe_notify(&self, _sink: impl NotifySink) -> Subscription<u64> {
///         Subscription::new(|| {})
///     }
/// }
///
/// let toy = Toy;
/// toy.subscribe_notify(Sink); // ERROR: unused `Subscription` that must be used——丢弃即死订阅
/// ```
///
/// 消费侧防丢唤醒安全序（登记先于首帧快照）——契约层自含最小演示（真实
/// 采用方用实现方的参考实现，如 `skeleton_infra` 的 `SyncStore`）：
///
/// ```
/// use skeleton::notify::{Notify, NotifySink};
/// use skeleton::{ActionSender, Effect, EffectRuntime, EffectWriter, Infallible, Reducer, Store, Subscription};
/// use std::sync::atomic::{AtomicU64, Ordering};
/// use std::sync::{Arc, Mutex};
///
/// struct Counter;
/// impl Reducer for Counter {
///     type State = u64;
///     type Action = u64;
///     type Op = Infallible;
///     fn initial(&self) -> u64 { 0 }
///     fn reduce(&self, s: &u64, a: u64, _: &mut EffectWriter<u64, Infallible>) -> u64 { s + a }
/// }
/// struct NoFx;
/// impl EffectRuntime<u64, Infallible> for NoFx {
///     fn run(&mut self, _: Effect<u64, Infallible>, _: &ActionSender<u64>) {}
/// }
///
/// struct Latch(Arc<Mutex<Vec<u64>>>);
/// impl NotifySink for Latch {
///     fn publish(&self, v: u64) { self.0.lock().unwrap().push(v); }
/// }
///
/// // 「六方法即全契约」的最小演示 store（真实参考实现见 skeleton_infra::runtime）。
/// struct ToyStore {
///     state: Mutex<u64>,
///     version: AtomicU64,
///     sinks: Arc<Mutex<Vec<Box<dyn NotifySink>>>>,
/// }
/// impl Store for ToyStore {
///     type State = u64;
///     type Action = u64;
///     type Op = Infallible;
///     fn dispatch(&self, a: u64) {
///         let v = {
///             *self.state.lock().unwrap() += a;
///             self.version.fetch_add(1, Ordering::Relaxed) + 1
///         };
///         // 实现方义务的演示形：锁外逐口投递、同拍同版本。
///         for s in self.sinks.lock().unwrap().iter() {
///             s.publish(v);
///         }
///     }
///     fn snapshot(&self) -> Arc<u64> { Arc::new(*self.state.lock().unwrap()) }
///     fn subscribe(&self, _: impl FnMut(&u64) + Send + 'static) -> Subscription<u64> {
///         Subscription::new(|| {})
///     }
///     fn sender(&self) -> ActionSender<u64> { ActionSender::new(|_| false) }
///     fn close(&self) {}
///     fn is_closed(&self) -> bool { false }
/// }
/// impl Notify<u64> for ToyStore {
///     fn subscribe_notify(&self, sink: impl NotifySink) -> Subscription<u64> {
///         self.sinks.lock().unwrap().push(Box::new(sink));
///         let sinks = Arc::clone(&self.sinks);
///         Subscription::new(move || sinks.lock().unwrap().clear())
///     }
/// }
///
/// let store = ToyStore {
///     state: Mutex::new(0),
///     version: AtomicU64::new(0),
///     sinks: Arc::new(Mutex::new(Vec::new())),
/// };
/// // ① 先登记：票据绑定持有（裸调用会被 `#[must_use]` 拦下，见上例）。
/// let seen = Arc::new(Mutex::new(Vec::new()));
/// let ticket = store.subscribe_notify(Latch(Arc::clone(&seen)));
/// // ② 后取首帧快照：快照之后的一切提交必有信号（防丢唤醒安全序）。
/// assert_eq!(*store.snapshot(), 0);
/// // ③ 提交 → 见版本变化 → 重取现态（版本跳跃 = 合并可检出）。
/// store.dispatch(5);
/// assert_eq!(*seen.lock().unwrap(), vec![1]);
/// assert_eq!(*store.snapshot(), 5);
/// // ④ 票据 Drop = 注销：此后不再投递。
/// drop(ticket);
/// store.dispatch(1);
/// assert_eq!(*seen.lock().unwrap(), vec![1]);
/// assert_eq!(*store.snapshot(), 6);
/// ```
pub trait Notify<S> {
    /// 登记投递口。票据 Drop = 注销（复用 `Subscription<S>` 语义：
    /// [`Subscription`] 恒 `#[must_use]`，丢弃票据即立即注销）。
    fn subscribe_notify(&self, sink: impl NotifySink) -> Subscription<S>;
}
