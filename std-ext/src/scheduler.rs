//! 同步任务调度器：延迟（after）/周期（every）任务排程，Clock 注入。
//!
//! 常驻零依赖件：纯 std，无 feature 门。**双层形态**（拍板点，论证见
//! scheduler 域性能锚（本地留存，未入库））：
//!
//! - **确定性内核（线程无关）**：最小堆（`BinaryHeap`+`Reverse`）按注入
//!   [`Clock`] 的单调面（`now_instant`）排程；[`Scheduler::tick`] 在调用
//!   线程同步点火全部到期任务并返回实际点火数。测试配 [`skeleton::clock::MockClock`]：
//!   `advance`+`tick` 零真实 sleep，时间线逐毫秒可断言（retry 域 Sleeper
//!   同哲学的调度版）；
//! - **驱动线程（生产外挂）**：[`Scheduler::spawn_worker`] 起单线程驱动，
//!   采用 **候选 Z（Owner + Backup 双观察者 Wake Protocol）**：专用 Wake Gate
//!   mutex 保护角色与唤醒槽位（`timer_owner`/`backup`/`waiters`），park 走
//!   `thread::park` / `thread::park_timeout`（sticky token 封闭复检到入睡窗），
//!   注册/取消/重臂/清扫四站点做 `generation++` + ≤2 定向 unpark。驱动线程
//!   属真实时钟面——MockClock 时间只在显式 `advance` 时流动，park 它无
//!   意义（tokio auto-advance 陷阱的反向对表：零自动前进，确定性面走
//!   tick）。OS 线程创建失败可观察：走 [`Scheduler::try_spawn_worker`] 的
//!   `io::Error`（失败零残留、调度器仍开放）；[`Scheduler::spawn_worker`]
//!   是失败带因 panic 的便利入口（issue#87）。worker 数完全由宿主控制
//!   （可多起、无 API 上限；Gate 内的 `waiters`/`timer_owner`/`backup` 是**唤醒路由用
//!   功能性槽位**，一 live worker 至多一槽、退出/stop/close 及时摘除，不是诊断编号
//!   账本、不累计 spawn 总数——#87 边界）；task capacity 只约束任务注册、
//!   **不限制** worker 数——生产建议单 worker（多 worker 互抢 pop；
//!   需要硬上限应另设 worker admission，不复用 task capacity，G29-D10）。

//! ### Z 角色分离与 deadline 及时性合同
//!
//! - **观察者集合**：Timer Owner（唯一 owner，`owner_armed=true` 时为武装观察者；
//!   `owner_armed=false` 表示执行 callback 的 Busy 态）与 Backup Observer（仅 owner
//!   忙/未臂且 `waiters` 非空时恰一名，`backup=Some(b)` 恒蕴含 `b ∈ waiters`）。
//!   其余在表 plain waiter 纯 `park()` 无限等，不持 deadline 观察臂。
//! - **循环顶分派序（LP-1）**：`stop`/`closed_g` → 退出交接（P6′）；`timer_owner==self`
//!   → owner 路径；`backup==self` → backup 路径；已在表/其余 → ④ State 重检后领取、
//!   自任 owner 或 fresh publish。交接规则：**先交接再执行**——owner 领取到期任务时
//!   若 `waiters` 非空，同 Gate CS pop 继任者并移交 `timer_owner`、定向 unpark 后，
//!   本线程以普通身份执行回调；backup 领取不改 `timer_owner`（清 backup + E3 重选后
//!   以普通 worker 身份执行）。**接管即检查**：继任者醒来首入口必经 State ④ 重检，
//!   禁止「任命→直接 park」，禁止跨回调沿用旧锚入睡（R1）。
//! - **backup 臂 H1–H5 与三相生命周期**：H1 Gate 读 `generation=g0` 与身份 → H2 独立
//!   State 锁读最近有效 deadline `d_b`（跳墓碑）→ H3 Gate 复核 `generation==g0`、
//!   身份在、`!closed_g`、`!stop` 后提交（`phase=committed`）→ H4 双锁外采样 Clock
//!   计算 `timeout = d_b.map(|d| d.saturating_sub(now_s))` → H5 无锁 park（进入
//!   `phase=pending`；`None` 空堆走 `park()` 无限 park，R2）。**醒后第一语句一律置
//!   `phase=discharged`**（token / timeout / spurious 三源不分），无条件回 LP-1 重检，
//!   绝不携带旧 `d_b` 直接再入睡。
//! - **空堆与四站点通知**：空堆观察者无限 `park()`，不做周期轮询（R2）；所有使有效
//!   deadline 从无到有或锚变化的成功发布路径（站点 1 注册 push、站点 2 cancel 赢家、
//!   站点 3 reclaim 回收数 >0、站点 4 Every 重臂 push）均经 Wake Gate 做 `generation++`
//!   并对 `timer_owner` 与 `backup` 各至多一次定向 unpark（合计每事件 **≤2** 定向 unpark；
//!   producer 线程自身 id 豁免这两路冗余 unpark，但绝不豁免 `generation++`，也不豁免
//!   身份移交/E3/stop/close 的唤醒）。四站点生产端恒为「先 State 锁、释放后再取 Gate」
//!   两段顺序获取；全协议唯一锁嵌套方向为 **Gate ⊃ State**（close 先 Gate 后放再 State）。
//! - **deadline 及时性四句式合同（非硬实时）**：
//!   ① backup 按最近有效 deadline `d_b` 计算等待超时，**超时目标不晚于该 deadline**
//!   （`max(0, d_b − now_s)` 的 `park_timeout`；空堆为无限 `park()`，正确性依赖
//!   sticky token 与四站点通知完备）。
//!   ② **timeout 到期后线程应重新检查 State；实际重新运行时间可能晚于 deadline**
//!   （OS 调度与唤醒延迟无数学上界，`park_timeout` 不承诺实际返回时刻）。
//!   ③ producer 锚变化**通过 `generation` 递增 + sticky unpark 使旧臂失效**（强制重采样）。
//!   ④ 实际 deadline overshoot **只按 `observed_wall_clock_overshoot` 实测**
//!   （p50/p95/p99/p99.9/max/样本量 N/负载分层/平台与 OS 版本）报告，**不承诺数学墙钟
//!   上界**；max 一律标注「观测极值，非数学最坏界限」。本调度器不新增硬实时承诺。
//! - **协议工作量模型（W-obs / W-duo）**：owner/继任观察步 = token 醒 + Gate×1 +
//!   State×1 + 墓碑跳过（摊销）+ claim O(log n)（+ 可选交接 episode）；backup 臂步 =
//!   token 醒 + Gate×2（初选快径 ×1）+ State×1（H2）+ 墓碑跳过与 E3 增量。显式排除：
//!   mutex 等待时长、OS 调度延迟、Clock 采样实现时长、callback 执行时长（无墙钟上界）。
//!   **劳动力可用性披露**：当 owner 忙且全部非 owner worker 都在执行 callback（在表
//!   为空）时无空闲观察者，到期条目执行延迟 ≤ 剩余 callback 时长（披露口径，非缺口）。
//! - **冗余醒披露**：D1 懒降级不清醒旧 backup（owner 重新臂时同 CS 清 `backup` 不
//!   unpark），旧 backup 醒后自降 plain——每 episode 至多 1 次冗余醒（有界、零领取）；
//!   stop 对无关 worker 不再造成共享 Condvar 广播虚假醒（定向 unpark）。
//!
//! 姿态（骨架哲学：fail-visible/显式/禁静默；语义对标 JDK
//! ScheduledThreadPoolExecutor 双形态、tokio `MissedTickBehavior`（gotchas
//! D14：默认 Burst 连发追赶是坑，默认必须不补发）、Linux timerfd 的
//! overrun 补发计数语义——本件显式不采纳补发）：
//!
//! - **every 语义 = 锚定周期，超载退化固定延迟**（拍板点）：重臂锚
//!   `prev_deadline + period`（零漂移）；回调超载（完成时刻已越过下锚）
//!   则改锚 `完成时刻 + period`——无补发无追帧，持续超载退化为 JDK
//!   scheduleWithFixedDelay 形态，绝不连发追赶；
//! - **FIFO 承诺边界（G29-D1）**：同 deadline 条目按注册 seq 排序的 FIFO
//!   只保证 heap pop/dispatch 预约顺序；多 worker / 并发 `tick` 下 callback
//!   的 start/completion **不保证 FIFO**（先 pop 的线程可能被调度暂停，
//!   后 pop 的先跑）。需要严格串行 FIFO ⇒ 单 worker + 单 tick owner；
//!   本件不引入全局 callback 执行锁。多 worker 并发形态（允许乱序、每
//!   任务 exactly-once）由测试钉死；
//! - **cancel 线性化点 = 状态原子位**：CAS 置位成功即承诺「此后不再点火」；
//!   已出堆条目的检查-执行窗口内落地的取消不可撤（本次照跑，文档化
//!   语义；单线程 tick 确定性面无此窗口）；执行中取消 ⇒ 周期任务不再
//!   重臂。**`cancel()==true` 的承诺边界 = 阻止未来 rearm/dispatch**（G29-D2）：
//!   若 fire 已过 PENDING 预检，已提交的这次 callback 不可撤——会在 cancel
//!   返回后才进入用户代码（非中断语义；强取消需 RUNNING 态 + 协作
//!   cancellation token，本件不承诺线程级中断）。`cancel` 幂等；句柄 RAII（Drop 即**静默** cancel：取消语义相同、
//!   不发 tracing 事件——宿主 subscriber 回调不得在析构里同步执行），
//!   [`TaskHandle::detach`]
//!   是 fire-and-forget 逃生门（只解除取消、不接管所有权，TaskCell 随之
//!   回收——#55）；
//! - **close = 关闸 + 清 pending + 在途跑完**（拍板点）：注册显式
//!   `Err(Closed)` 禁静默；pending 全部标 Cancelled（句柄侧可见）；在途
//!   回调跑完为止（同步代码无中断面），驱动线程随后退出
//!   （[`WorkerHandle::join`] = close + join；丢弃句柄（Drop）= 只停该
//!   worker 的 per-worker 停信标——不关闸、不 join，其余 worker 与既有登记
//!   不受影响——#72）；close 返回**不等待**在途回调完成（admission/queued-task
//!   barrier，不是 in-flight completion barrier——已出堆条目不在堆内，close
//!   不追踪它们，G29-D3）；join 只 join 自己的线程，join-all 必须逐个 join
//!   全部句柄；
//! - **回调 panic 不杀驱动与三层 catch 边界**：用户 callback 由 L1 `catch_unwind` 摘除
//!   并计 [`Scheduler::panic_count`]（周期任务 panic 后摘除不再臂，JDK 语义）。worker
//!   驱动循环采用 L2/L3 分层死前交接：
//!   - **L2（fire 点火驱动段 catch）**：包住单条目出堆后的 `fire` 调用——命中非 L1 的
//!     框架 panic ⇒ `panic_count` +1 → P6′ 死前交接 → 正常 `return`（`join` 得 `Ok`，
//!     不静默带病续跑，G29-D6）。L2 消费 panic 后不 rethrow。
//!   - **L3（本方案新增的外层 loop-step catch）**：在锁临界区外包裹每一轮循环体框架步
//!     （`worker_passes`、stop/closed 检查、`reclaim_cancelled` 含锁外用户捕获物析构、
//!     循环锚计算、锁外 Clock 取样、LP-1/P2′/P2b/P3′ 非 fire 段、H1–H4 握手、H5 park
//!     调用）。因 catch 位于闭包外，捕获时全部局部锁 guard 已随 unwind drop（本线程
//!     0 锁）。命中后先经 `p6_prime_l3_safe`（单 Gate 锁 `into_inner` 毒化恢复、零分配、
//!     不取 State 锁、纯字段/槽位整理与自洽校验，外再套内层 `catch_unwind`）完成 P6′
//!     清账/继任/E3，再 `resume_unwind` **原 panic payload**（不替换、不吞、**不计入**
//!     `panic_count`），经 [`WorkerHandle::join`] 原样重抛（句柄 Drop 弃置时不可观察）。
//!     若交接函数内部二次 panic 或自洽验证失败，立即 `std::process::abort()` fail-stop
//!     ——理由：名册半更新不能留给其余 worker 继续按不变量使用，而 Rust 对 unwind 中
//!     二次 panic 的原生处理同样是 abort；显式 abort 立即由内核终止进程，不执行额外
//!     析构器/宿主回调、不做二次 panic 格式化分配，干净可预期。正常路径下交接成功且
//!     校验通过必走 `resume_unwind` 原 payload，不吞原 panic。
//!   - 点火段 panic 退出的 worker，其出堆未退役条目的额度由该句柄 cancel/Drop 或
//!     调度器消亡释放（不在 close 清扫面内）；
//! - **时钟回拨**：deadline 全程走单调面（SystemClock=Instant 不回拨；
//!   MockClock 后退在类型层不可表达）——回拨坑不存在；**前跳**（advance
//!   大步 / Instant 前跳）= 到期即火 + 周期任务按超载规则重锚（不补跳空
//!   期，测试钉死）；
//! - **重入安全**：点火在堆锁外——回调内 after/every/cancel/close 合法
//!   （无自死锁），测试钉死；
//! - **溢出语义（G29-D12，fail-visible 分层）**：**注册** deadline
//!   `now+delay` 溢出 ⇒ 带因 panic（clock.rs armor：Instant + 巨大 Duration
//!   平台 panic 坑）；**周期重臂**锚 `prev+period` 溢出/越锚 ⇒ fallback
//!   `完成时刻+period` 固定延迟（无补发），fallback 再溢出才 panic——单调
//!   钟下锚溢出必连带 fallback 溢出（完成时刻 ≥ 锚），故锚溢出的实际表现
//!   是 panic，fallback 分支承接的是超载越锚而非溢出；
//! - **有界准入**（#58）：[`Scheduler::set_capacity`] 设活跃注册数上限
//!   （0=无界；默认不盲设有界默认值——#56 已评审并拍板保持无界
//!   2026-11-23，见 `docs/reference.md` §资源上限与默认值的决定记录）；
//!   触顶 ⇒ typed 拒绝（[`AdmissionError::Full`]，任务**不入堆**、不部分
//!   插入、禁静默丢回调）；额度随注册退役（点火/取消/关闸/panic）**恰好
//!   一次**释放；既有 `after`/`every` 触顶时 panic（fail-visible），typed
//!   拒绝面走 `try_after`/`try_every`；
//! - **惰性墓碑 + 阈值清扫**（#52 阈值；#109/#123 触发面 =「取消代数 +
//!   扫描纪元」）：cancel 不摘堆（O(1) 提交 + 有界 Wake Gate 同步：CAS + `cancel_epoch`
//!   递增 + Gate ×1 + ≤2 定向 unpark，**不取 State 锁**、不扫堆、无分配），死亡条目到点
//!   弹出时摘除且**不递减**任何计数（下次扫描按堆内实况重算）；驱动 park
//!   锚跳过堆顶墓碑（墓碑不是有效 deadline ⇒ 驱动不为它多醒一拍）；
//!   「上次扫描以来的取消数」达绝对下限时锁内扫堆统计**真实**墓碑数，真实
//!   数同时过绝对下限与比例阈值才重建堆（只留 PENDING 条目，被摘条目移出
//!   锁外析构）；扫描纪元在锁内发布 ⇒ 扫描期间落地的取消仍比已发布扫描新，
//!   必然促成下次再扫（不会被归零抹掉）⇒ 已取消的远期条目在原 deadline
//!   之前回收；执行语义不变（已出堆检查-执行窗口内落地的取消仍不可撤、
//!   仍照跑）。**回收 liveness 前提（G29-D8）**：清扫只由 worker loop、
//!   `tick` 或后续 `register` 维护驱动；无 driver（无 worker、不再
//!   tick/register）时 cancel 只即时释放 live 额度，callback captures 留堆
//!   至下一次维护或 [`Scheduler::close`]——不承诺即时回收（要即时回收需
//!   同步清扫或显式 compact，与 cancel O(1) 互斥，本件不做）。
//!
//! log-embed 埋点（`log-embed` feature，默认关=宏消除零开销）：target
//! `skeleton::scheduler::{register,cancel,close,fire,worker}`。级别规范
//! （骨架默认：正常流转=debug / 异常路径=warn / 终态=info）：注册/取消/
//! 点火/墓碑跳过=debug；关闸拒绝注册、容量触顶拒绝注册、回调 panic、
//! 超载退化重臂、驱动内部 panic=warn；close（清 pending）=info；**worker
//! 退出不发事件**（teardown 有界路径禁止同步调 host subscriber，G29-D7）
//! ——退出确认经 `WorkerHandle::join`/`panic_count`/`worker_passes` 读侧。seq（堆条目
//! 序号）进字段承载 register↔fire 跨事件关联；埋点全部在状态锁外发射
//!（订阅方 IO 不持锁，坑面同「睡眠持锁」）。
//!
//! # Examples
//!
//! MockClock 确定性时间线（零真实 sleep）：
//!
//! ```
//! use std::sync::atomic::{AtomicU32, Ordering};
//! use std::sync::Arc;
//! use std::time::Duration;
//!
//! use skeleton::clock::MockClock;
//! use std_ext::scheduler::Scheduler;
//!
//! let clock = Arc::new(MockClock::new());
//! let sched = Scheduler::new(clock.clone());
//! let hits = Arc::new(AtomicU32::new(0));
//! let hits2 = Arc::clone(&hits);
//! sched
//!     .after(Duration::from_millis(100), move || {
//!         hits2.fetch_add(1, Ordering::SeqCst);
//!     })
//!     .unwrap()
//!     .detach();
//! clock.advance(Duration::from_millis(100));
//! assert_eq!(sched.tick(), 1);
//! assert_eq!(hits.load(Ordering::SeqCst), 1);
//! assert_eq!(sched.tick(), 0); // 一次性任务不复火
//! ```

use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
#[cfg(test)]
use std::sync::Condvar;
use std::sync::atomic::{
    AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering as AtomicOrd,
};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use skeleton::clock::Clock;

// ── 任务态原子词（终态不可逆；cancel 的线性化点）──

const PENDING: u8 = 0;
const CANCELLED: u8 = 1;
const DONE: u8 = 2;

/// 关闸后注册的显式拒绝（fail-visible 禁静默）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Closed;

impl fmt::Display for Closed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "scheduler closed: registration rejected（关闸后注册显式拒绝）"
        )
    }
}

impl std::error::Error for Closed {}

/// 有界准入的 typed 拒绝（issue#58）：过载**不** panic、**不**静默丢回调。
///
/// 与既有 admission 面同族：`SyncStore::try_dispatch` 的
/// `AdmissionOutcome::{Accepted, Full, Closed}`、`FxScope` 的
/// `AdmissionError::{Closed, PendingFull, TrackedFull}`——本域只取关闸与
/// 触顶两个成因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdmissionError {
    /// 关闸后注册（与 [`Closed`] 同义）。
    Closed,
    /// 活跃注册数达上界（[`Scheduler::set_capacity`]）——任务**未入堆**
    /// （不部分插入）；拒绝计数见 [`Scheduler::rejected_registrations`]。
    Full,
}

impl fmt::Display for AdmissionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Closed => write!(
                f,
                "scheduler closed: registration rejected（关闸后注册显式拒绝）"
            ),
            Self::Full => write!(
                f,
                "scheduler registration capacity exhausted（活跃注册数达上界）"
            ),
        }
    }
}

impl std::error::Error for AdmissionError {}

/// 墓碑清扫阈值（#52）——绝对下限：**上次扫描以来**的取消次数与堆内**真实**
/// 墓碑数都须达此值才可能触发重建（少量取消不触发 O(n) 扫堆/重建）。
const TOMBSTONE_FLOOR: usize = 16;

/// 墓碑清扫阈值（#52）——比例阈值：真实墓碑数 × 此值 ≥ 堆条目数 ⇒ 才值得
/// 重建（大堆里的少量墓碑不长期滞留，也不频繁重建）。
const TOMBSTONE_RATIO: usize = 4;
/// 任务胞：状态词 + 任务体（cancel 的线性化点就是 `state` 上的 CAS）。
struct TaskCell {
    state: AtomicU8,
    kind: TaskKind,
}

enum TaskKind {
    /// 一次性：点火即终态（Done）。`take` 语义（stable 上面板：`&Box<dyn
    /// FnOnce>` 不可 move 调用，Mutex<Option<_>> 是 tokio/async-std 同款
    /// 内部解法）——回调体只可能被取出执行一次，双执行结构性排除。
    Once(std::sync::Mutex<Option<Box<dyn FnOnce() + Send + Sync + 'static>>>),
    /// 周期：锚定重臂（超载退化固定延迟）；panic 摘除不再臂。
    Every {
        period: Duration,
        fire: Box<dyn Fn() + Send + Sync + 'static>,
    },
}

/// 堆条目：deadline 升序 + seq 升序（同 deadline 按注册序 FIFO 平局）。
struct Entry {
    deadline: Instant,
    seq: u64,
    task: Arc<TaskCell>,
}

impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        self.deadline == other.deadline && self.seq == other.seq
    }
}

impl Eq for Entry {}

impl Ord for Entry {
    fn cmp(&self, other: &Self) -> Ordering {
        // 包 Reverse 入最大堆后 = deadline 早 / seq 小者先出。
        self.deadline
            .cmp(&other.deadline)
            .then(self.seq.cmp(&other.seq))
    }
}

impl PartialOrd for Entry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

struct HeapState {
    heap: BinaryHeap<Reverse<Entry>>,
    closed: bool,
    next_seq: u64,
    /// 清扫已计账到的取消代数（#109；只在状态锁内读写）。
    ///
    /// `Shared::cancel_epoch - scanned_epoch` = 上次扫描以来落地的取消次数，
    /// 是**扫描触发**（不是堆内墓碑精确数）。扫描时在锁内发布为当时快照 ⇒
    /// 落后于已发布扫描的取消必然促成下一次扫描，不会被归零抹掉。
    scanned_epoch: u64,
}

/// 驱动线程名（诊断面：线程列表可归因谁在跑；多 worker 共用同名，#87）。
/// Z 的内部 `WorkerId` 仅用于 Gate 内唤醒路由与 self-exclusion 比较，不作
/// 公开诊断编号、不进日志字段（#87 边界）。
const WORKER_THREAD_NAME: &str = "scheduler-worker";

/// Z 唤醒路由 worker id（spawn 序单调分配，u32，仅内部路由/身份比较用）。
type WorkerId = u32;

/// `WorkerNode::wait_slot` 空值哨兵（不在 `GateState::waiters` 内）。
const SLOT_NONE: usize = usize::MAX;

/// worker 生命周期/唤醒意图角色（编码进原子 u8；写点全部在 Gate CS，仅
/// `node` 字段本身经原子写以支持 `Arc<WorkerNode>` 共享，Gate 互斥保证序）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum Role {
    Starting = 0,
    TimerOwner = 1,
    WorkWaiter = 2,
    Running = 3,
    Exiting = 4,
    Exited = 5,
}

impl Role {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::TimerOwner,
            2 => Self::WorkWaiter,
            3 => Self::Running,
            4 => Self::Exiting,
            5 => Self::Exited,
            _ => Self::Starting,
        }
    }
}

/// backup arm 三相生命周期（§4.1）：栈上局部相位，不占 Gate/State 生产字段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum ArmPhase {
    None = 0,
    Committed = 1,
    Pending = 2,
    Discharged = 3,
}

/// Z 唤醒路由节点：Gate 保护的角色/槽位载体。
///
/// 所有可变槽位字段（`wait_slot`/`pending_role`/`role`）仅在 Gate 临界区内
/// 读写（Gate mutex 提供 happens-before，故原子序用 Relaxed）；`stop` 按
/// #72 / M-4 用 SeqCst；`handle` 线程体首指令 `set`（INV-HANDLE 先于入表）。
/// **无 `backup` 专属缓存字段**（名册唯一事实源在 `GateState`）。
struct WorkerNode {
    id: WorkerId,
    handle: OnceLock<Arc<thread::Thread>>,
    wait_slot: AtomicUsize,
    stop: Arc<AtomicBool>,
    /// 本次唤醒意图/角色记录槽（正典 §1.1 `pending_role`；仅 Gate CS 内写、醒后 Gate 内读）。
    pending_role: AtomicU8,
    role: AtomicU8,
    #[cfg(test)]
    unpark_count: AtomicUsize,
    #[cfg(test)]
    park_state: AtomicBool,
}

impl WorkerNode {
    fn new(id: WorkerId) -> Self {
        Self {
            id,
            handle: OnceLock::new(),
            wait_slot: AtomicUsize::new(SLOT_NONE),
            stop: Arc::new(AtomicBool::new(false)),
            pending_role: AtomicU8::new(Role::Starting as u8),
            role: AtomicU8::new(Role::Starting as u8),
            #[cfg(test)]
            unpark_count: AtomicUsize::new(0),
            #[cfg(test)]
            park_state: AtomicBool::new(false),
        }
    }

    fn role(&self) -> Role {
        Role::from_u8(self.role.load(AtomicOrd::Relaxed))
    }
}

/// Wake Gate 保护域（`Mutex<GateState>`，与 State 锁的唯一嵌套方向为 Gate ⊃ State）。
///
/// `timer_owner` / `backup` 持有对应 `WorkerNode` 的 `Arc`（身份判定取 `.id`），
/// 使四站点与交接/E3 对句柄做 **O(1) 定向 unpark** 而无需遍历 `waiters`；
/// 身份唯一事实源仍为这两字段 + `waiters`（`INV-BACKUP`：`backup=Some(b)` ⇒
/// `b ∈ waiters ∧ timer_owner.is_some() ∧ !owner_armed`）。
struct GateState {
    generation: u64,
    timer_owner: Option<Arc<WorkerNode>>,
    owner_armed: bool,
    backup: Option<Arc<WorkerNode>>,
    /// waiter 表：backing capacity 按历史峰值保留至 `GateState` drop（内存 O(peak
    /// 并发在册 worker 数)），不在 Gate 内 shrink（锁内 dealloc 违白名单）；
    /// 任何 push 前均在同 Gate CS 证明 `len < capacity`（扩容只在 Gate 外备好后装入）。
    waiters: Vec<Arc<WorkerNode>>,
    closed_g: bool,
}

impl GateState {
    fn new() -> Self {
        Self {
            generation: 0,
            timer_owner: None,
            owner_armed: false,
            backup: None,
            waiters: Vec::new(),
            closed_g: false,
        }
    }
}

/// Z 测试基建（仅 `cfg(test)` 构建存在，生产零字段零分支）。
#[cfg(test)]
struct ZTestInfra {
    // 停靠闸（SettleGate 形态；H1–H4 停靠在对应锁释放后的协议边 e1–e4，防持锁互等）
    backup_elect_dock: SettleGate,
    backup_reelect_dock: SettleGate,
    h1_dock: SettleGate,
    h2_dock: SettleGate,
    h3_dock: SettleGate,
    h4_dock: SettleGate,
    e0_dock: SettleGate,
    e5_dock: SettleGate,
    pre_lp1_dock: SettleGate,
    owner_arm_hook: SettleGate,
    transfer_dock: SettleGate,
    exit_dock: SettleGate,
    tau0_dock: SettleGate,
    tau0_sp_dock: SettleGate,
    /// 一次性 spurious 注入令牌（0=无，1=ForceSpurious；AtomicUsize::swap 消费）。
    park_fault: AtomicU8,
    /// L3 故障注入器（§8.6 FaultHook）：site 1=reclaim / 2=clock_sample / 3=next_pending_deadline / 4=gate_cs。
    fault_site: AtomicU8,
    fault_mode: AtomicU8,
    fault_consumed: AtomicBool,
    // 探针账
    backup_arm_gen: AtomicU64,
    backup_phase: AtomicU8,
    tok_ret_cnt: AtomicU64,
    timeout_ret_cnt: AtomicU64,
    sp_ret_cnt: AtomicU64,
    h5_return_total: AtomicU64,
    h2_state_read_seq: AtomicU64,
    last_h5_entry_h2_seq: AtomicU64,
    last_h2_seq_at_spurious_return: AtomicU64,
    tok_ret_at_sp_return: AtomicU64,
    last_h5_timeout_ms: AtomicU64,
    h5_inflight: AtomicUsize,
    max_h5_inflight: AtomicUsize,
    prev_h5_entry_h2_seq: AtomicU64,
    h5_without_h2_reentry: AtomicU64,
    p6_exit_handoff_total: AtomicU64,
    l3_enter_cnt: AtomicU64,
    handoff_done_before_unwind: AtomicBool,
    /// 真实全堆扫描次数（越过代数下限、完成 resident 计数；区分 O(1) 早退）。
    tombstone_scans: AtomicUsize,
    /// 实际进入并执行堆重建的次数（扫描后是否走到重建探针）。
    rebuild_scans: AtomicUsize,
    // ── waiter backing 锁外容量准备测试缝与命中计数（仅 cfg(test)）──
    /// 阶段 B candidate 备妥后、重取 Gate 前停靠（此处不持任何锁，防死锁可安全布防）。
    cap_prep_dock: SettleGate,
    /// 一次性 `try_reserve_exact` CapacityOverflow 注入（swap 消费）：置 target=usize::MAX。
    reserve_overflow_inject: AtomicBool,
    /// 一次性 candidate target 覆盖（0=正常几何公式；>0 强制用该值做 try_reserve_exact）。
    cap_target_override: AtomicUsize,
    cap_prepared_outside: AtomicUsize,
    cap_installs: AtomicUsize,
    cap_retry_insufficient: AtomicUsize,
    cap_spare_skips: AtomicUsize,
    /// 锁外 Vec Drop 探针账：ok = 锁外释放次数（线程本地 Gate CS 深度==0），fail = Gate CS 内释放次数（深度>0）。
    cap_drop_probe_ok: Arc<AtomicUsize>,
    cap_drop_probe_fail: Arc<AtomicUsize>,
    /// 一次性阶段 B 停靠闸令牌（true → swap(false) 后布防 cap_prep_dock 一次，防其它并发 worker 误停）。
    cap_prep_once: AtomicBool,
    last_candidate_cap: AtomicUsize,
    /// 最近一次安装进 `g.waiters` 的 candidate.capacity()（swap 前记录）。
    last_installed_candidate_cap: AtomicUsize,
    /// 本 Scheduler 的分配探针 tag（0=不计负载探针；z_cap 测试建实例后、起 worker 前赋值）。
    gate_probe_tag: AtomicU64,
}

#[cfg(test)]
impl ZTestInfra {
    fn new() -> Self {
        let this = Self {
            backup_elect_dock: SettleGate::new(),
            backup_reelect_dock: SettleGate::new(),
            h1_dock: SettleGate::new(),
            h2_dock: SettleGate::new(),
            h3_dock: SettleGate::new(),
            h4_dock: SettleGate::new(),
            e0_dock: SettleGate::new(),
            e5_dock: SettleGate::new(),
            pre_lp1_dock: SettleGate::new(),
            owner_arm_hook: SettleGate::new(),
            transfer_dock: SettleGate::new(),
            exit_dock: SettleGate::new(),
            tau0_dock: SettleGate::new(),
            tau0_sp_dock: SettleGate::new(),
            park_fault: AtomicU8::new(0),
            fault_site: AtomicU8::new(0),
            fault_mode: AtomicU8::new(0),
            fault_consumed: AtomicBool::new(false),
            backup_arm_gen: AtomicU64::new(0),
            backup_phase: AtomicU8::new(ArmPhase::None as u8),
            tok_ret_cnt: AtomicU64::new(0),
            timeout_ret_cnt: AtomicU64::new(0),
            sp_ret_cnt: AtomicU64::new(0),
            h5_return_total: AtomicU64::new(0),
            h2_state_read_seq: AtomicU64::new(0),
            last_h5_entry_h2_seq: AtomicU64::new(0),
            last_h2_seq_at_spurious_return: AtomicU64::new(0),
            tok_ret_at_sp_return: AtomicU64::new(0),
            last_h5_timeout_ms: AtomicU64::new(0),
            h5_inflight: AtomicUsize::new(0),
            max_h5_inflight: AtomicUsize::new(0),
            prev_h5_entry_h2_seq: AtomicU64::new(u64::MAX),
            h5_without_h2_reentry: AtomicU64::new(0),
            p6_exit_handoff_total: AtomicU64::new(0),
            l3_enter_cnt: AtomicU64::new(0),
            handoff_done_before_unwind: AtomicBool::new(false),
            tombstone_scans: AtomicUsize::new(0),
            rebuild_scans: AtomicUsize::new(0),
            cap_prep_dock: SettleGate::new(),
            reserve_overflow_inject: AtomicBool::new(false),
            cap_target_override: AtomicUsize::new(0),
            cap_prepared_outside: AtomicUsize::new(0),
            cap_installs: AtomicUsize::new(0),
            cap_retry_insufficient: AtomicUsize::new(0),
            cap_spare_skips: AtomicUsize::new(0),
            cap_drop_probe_ok: Arc::new(AtomicUsize::new(0)),
            cap_drop_probe_fail: Arc::new(AtomicUsize::new(0)),
            cap_prep_once: AtomicBool::new(false),
            last_candidate_cap: AtomicUsize::new(0),
            last_installed_candidate_cap: AtomicUsize::new(0),
            gate_probe_tag: AtomicU64::new(0),
        };
        this.warm_test_dock_mutexes();
        this
    }

    /// 测试停靠闸 Mutex 在夹具构造期预锁放一次（仅测试面，不改 armed/entered/cv 状态）。
    /// macOS 等非 futex 平台的 std `Mutex` 用 `OnceBox` 在首次 `lock()` 惰性分配
    /// `pthread_mutex_t`（1.96.0 `sys/sync/mutex/pthread.rs` 实测）；§8.1 规定的 E1/E3 CS 内
    /// 测试停靠 `backup_elect_dock`/`backup_reelect_dock` 在未布防 `park()` 时也会先取
    /// `SettleGate.state` 锁再早退。若不在本测试装配期（无 worker、无 Gate CS）预初始化，
    /// 这把测试夹具 OS mutex 的首锁会落进 worker 的 Gate CS 测量窗被全局分配探针捕获
    /// （CI macOS backtrace 实证 `SettleGate::park` ← `backup_elect_dock.park()`）。
    fn warm_test_dock_mutexes(&self) {
        let docks = [
            &self.backup_elect_dock,
            &self.backup_reelect_dock,
            &self.h1_dock,
            &self.h2_dock,
            &self.h3_dock,
            &self.h4_dock,
            &self.e0_dock,
            &self.e5_dock,
            &self.pre_lp1_dock,
            &self.owner_arm_hook,
            &self.transfer_dock,
            &self.exit_dock,
            &self.tau0_dock,
            &self.tau0_sp_dock,
            &self.cap_prep_dock,
        ];
        for d in docks {
            drop(d.state.lock().unwrap_or_else(PoisonError::into_inner));
        }
    }

    fn arm_force_spurious(&self) {
        self.park_fault.store(1, AtomicOrd::SeqCst);
    }

    fn arm_fault(&self, site: u8, mode: u8) {
        self.fault_consumed.store(false, AtomicOrd::SeqCst);
        self.fault_mode.store(mode, AtomicOrd::SeqCst);
        self.fault_site.store(site, AtomicOrd::SeqCst);
    }

    fn fault_check(&self, site: u8, mode: u8, tag: &'static str) {
        // site=2 时钟采样按 #101 恒锁外执行（§8.6 lock_held 格对 Clock 亦为无锁调用）。
        let mode_hit = site == 2 || self.fault_mode.load(AtomicOrd::Relaxed) == mode;
        if self.fault_site.load(AtomicOrd::Relaxed) == site
            && mode_hit
            && !self.fault_consumed.swap(true, AtomicOrd::SeqCst)
        {
            std::panic::panic_any(tag);
        }
    }
}

/// OS 线程创建注入缝（issue#87，仅测试替换）：生产恒 [`spawn_worker_thread`]。
///
/// `fn` 指针而非 `dyn Fn`：开销只在起 worker 时一次间接调用（起 worker 是
/// 冷路径；注册/点火热路径零成本）。
type SpawnFn = fn(&str, Box<dyn FnOnce() + Send>) -> std::io::Result<JoinHandle<()>>;

/// 生产 spawner（issue#87）：`Builder::spawn` 把 OS 线程创建失败作为
/// `io::Result` 返回（裸 `thread::spawn` 会 panic ⇒ 调用方无从恢复）。
fn spawn_worker_thread(
    name: &str,
    body: Box<dyn FnOnce() + Send>,
) -> std::io::Result<JoinHandle<()>> {
    thread::Builder::new().name(name.to_owned()).spawn(body)
}

/// 状态锁窗口停车闸（**仅 `cfg(test)` 构建存在**）：把状态机停在「已裁决、
/// 未提交」的锁内窗口里，供确定性交错测试——issue#95 的容量发布窗口
/// （`register_gate`）、#109 的清扫扫描窗口（`reclaim_gate`）。生产构建无本
/// 类型、热路径无任何检查。
#[cfg(test)]
struct SettleGate {
    state: Mutex<SettleState>,
    cv: Condvar,
}

#[cfg(test)]
struct SettleState {
    armed: bool,
    entered: bool,
}

#[cfg(test)]
impl SettleGate {
    fn new() -> Self {
        Self {
            state: Mutex::new(SettleState {
                armed: false,
                entered: false,
            }),
            cv: Condvar::new(),
        }
    }

    /// 停靠点调用（**持 `shared.state` 锁时进入**）：布防则置进入位并 park 到放行。
    fn park(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if !state.armed {
            return;
        }
        state.entered = true;
        self.cv.notify_all();
        while state.armed {
            state = self.cv.wait(state).expect("capacity gate poisoned");
        }
    }

    /// 测试面：布防（清上一轮进入位）。
    fn arm(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.armed = true;
        state.entered = false;
    }

    /// 测试面：有界等待停靠线程进入窗口（OS 时钟 Condvar 超时，非 sleep）。
    fn wait_entered(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        while !state.entered {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (next, _) = self
                .cv
                .wait_timeout(state, deadline - now)
                .expect("capacity gate poisoned");
            state = next;
        }
        true
    }

    /// 测试面：放行并解除布防（后续注册不再停靠）。
    fn release(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.armed = false;
        self.cv.notify_all();
    }
}

struct Shared {
    clock: Arc<dyn Clock>,
    // ponytail: 单全局状态锁，注册竞争下吞吐负扩展（multidim ③ 实测
    // 6.2M→2.9M ops/s @1→8 线程）——deadline 全序要求堆顶唯一，分片破坏
    // 语义；驱动线程单线程形态下注册竞争非热路径，分片锁/无锁堆留待真实
    // 多注册方负载出现再升。
    state: Mutex<HeapState>,
    /// Wake Gate（Z 协议角色/槽位/generation/closed_g 唯一同步域）。锁序：只允许
    /// Gate ⊃ State 嵌套；producer 四站点 State→Gate 顺序两段（禁持 State 取 Gate）。
    gate: Mutex<GateState>,
    next_worker_id: AtomicU32,
    panics: AtomicU64,
    worker_passes: AtomicU64,
    /// 活跃注册数（#58）：未退役的注册数——堆内待执行条目 + **执行中**的
    /// 周期任务（它仍持有一条注册，除非被取消否则会被重臂）。
    ///
    /// **不等于 `heap.len()`**：堆内还含已取消的惰性墓碑（#52 清扫前）。
    live: AtomicUsize,
    /// 活跃注册数上限（#58）：0 = 无界（默认形态——不盲设有界默认值；#56
    /// 已评审并拍板保持无界 2026-11-23，见 `docs/reference.md` §资源上限与
    /// 默认值的决定记录）。与 `SyncStore::set_capacity` 同款口径。
    capacity: AtomicUsize,
    /// 因容量上界被拒的注册次数（#58；闸关拒发不计入，同 `FxCounts::rejected`）。
    rejected: AtomicU64,
    /// 注册停靠闸（**仅 `cfg(test)`**，issue#95）：`register` 在「已按旧 cap
    /// 裁决、尚未入堆」的状态锁窗口停靠——`set_capacity` 此刻必被同一把锁挡住。
    #[cfg(test)]
    register_gate: SettleGate,
    /// 清扫停靠闸（**仅 `cfg(test)`**，#109）：`reclaim_cancelled` 在「扫描已
    /// 定稿、纪元已发布、尚未解锁」的状态锁窗口停靠——此时落地的取消只能靠
    /// 代数留痕促成下次再扫。
    #[cfg(test)]
    reclaim_gate: SettleGate,
    /// Z 测试停靠与探针基建（仅 `cfg(test)` 字段，生产零布局增量）。
    #[cfg(test)]
    z_test: ZTestInfra,
    /// 取消代数（#109/#123）：每次**成功**取消 +1（O(1)，不摘堆、不取状态锁、
    /// 不扫堆）。单调不减、永不归零——清扫按它相对 `HeapState::scanned_epoch`
    /// 的增量决定是否扫堆；落在扫描快照之后的取消仍比已发布的扫描新，因而
    /// 必然促成下一次扫描（不会被归零抹掉）；自然弹出也无须递减。
    cancel_epoch: AtomicU64,
    /// OS 线程创建注入缝（issue#87）：生产恒 [`spawn_worker_thread`]，测试换
    /// 成失败桩以确定性模拟创建失败。`fn` 指针 ⇒ 只在起 worker 时一次间接
    /// 调用（热路径零成本）。
    spawn: SpawnFn,
}

/// 埋点 kind 字段值（公开入口名：Once=after / Every=every）。log-embed 门内
/// 纯函数，feature 关时整体不存在。
#[cfg(feature = "log-embed")]
fn task_kind_name(kind: &TaskKind) -> &'static str {
    match kind {
        TaskKind::Once(_) => "after",
        TaskKind::Every { .. } => "every",
    }
}

/// 状态锁：中毒恢复（`into_inner`）——锁内零用户代码（回调点火/堆摘除全
/// 在锁外），毒位只可能来自框架自身 bug；状态无跨调用不变量可破坏
/// （close 后 heap 恒空 + closed 恒真），恢复继续（clock.rs 毒锁纪律同款）。
fn lock(state: &Mutex<HeapState>) -> MutexGuard<'_, HeapState> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    /// 退役一次注册（#58）：CAS `PENDING`→终态；**CAS 赢家释放额度**
    /// （恰好一次——取消 / 点火 / 关闸 / panic 四条退役路径共用此闸门，
    /// 杜绝重复释放与漏释放）。
    fn retire(&self, cell: &TaskCell, terminal: u8) -> bool {
        let won = cell
            .state
            .compare_exchange(PENDING, terminal, AtomicOrd::SeqCst, AtomicOrd::SeqCst)
            .is_ok();
        if won {
            self.live.fetch_sub(1, AtomicOrd::SeqCst);
        }
        won
    }
}
/// 同步任务调度器（`Arc` 内脏，[`Clone`] 廉价共享；注册/点火/关闭线程安全）。
///
/// 见[模块文档](self)双层形态与语义拍板。
///
/// **生产驱动启动失败可观察**（issue#87）：[`Scheduler::try_spawn_worker`]
/// 把 OS 线程创建失败作为 `io::Error` 原样返回（失败零残留、调度器保持
/// 开放）；[`Scheduler::spawn_worker`] 是 fail-visible 便利入口（失败带因
/// panic）。启动失败后确定性内核不受影响——注册照常受理，显式
/// [`Scheduler::tick`] 仍按 deadline 点火。
#[derive(Clone)]
pub struct Scheduler {
    shared: Arc<Shared>,
}

impl fmt::Debug for Scheduler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Scheduler")
            .field("closed", &self.is_closed())
            .finish()
    }
}

impl Scheduler {
    /// 新调度器：时间源注入（生产 [`SystemClock`](skeleton::clock::SystemClock)，
    /// 测试 [`MockClock`](skeleton::clock::MockClock) 确定性时间线）。
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self::build(clock, spawn_worker_thread)
    }

    /// 注入缝构造（issue#87，仅测试）：换掉 OS 线程创建实现，确定性模拟创建
    /// 失败（不依赖真实 OS 线程资源耗尽）。
    #[cfg(test)]
    fn with_spawn(clock: Arc<dyn Clock>, spawn: SpawnFn) -> Self {
        Self::build(clock, spawn)
    }

    fn build(clock: Arc<dyn Clock>, spawn: SpawnFn) -> Self {
        Self {
            shared: Arc::new(Shared {
                clock,
                state: Mutex::new(HeapState {
                    heap: BinaryHeap::new(),
                    closed: false,
                    next_seq: 0,
                    scanned_epoch: 0,
                }),
                gate: Mutex::new(GateState::new()),
                next_worker_id: AtomicU32::new(1),
                panics: AtomicU64::new(0),
                worker_passes: AtomicU64::new(0),
                live: AtomicUsize::new(0),
                capacity: AtomicUsize::new(0), // 0 = 无界（默认）
                rejected: AtomicU64::new(0),
                #[cfg(test)]
                register_gate: SettleGate::new(),
                #[cfg(test)]
                reclaim_gate: SettleGate::new(),
                #[cfg(test)]
                z_test: ZTestInfra::new(),
                cancel_epoch: AtomicU64::new(0),
                spawn,
            }),
        }
    }

    /// 登记一次性任务：`delay` 后点火一次。`delay=0` 合法（下个 tick 即火）。
    ///
    /// **点火前提（防静默）**：注册仅入堆——生产形态必须 [`Scheduler::spawn_worker`]
    /// 起驱动线程（或确定性测试面显式 [`Scheduler::tick`]），否则任务**永不点火**
    /// 且注册返回 `Ok` 无提示。
    ///
    /// # Panics
    ///
    /// `delay` 过大致 `now + delay` 溢出 Instant 表示范围（clock.rs armor
    /// 同款 fail-closed 带因 panic）。
    ///
    /// 触顶（[`Scheduler::set_capacity`] 配了上界且活跃注册数达上界）：
    /// **panic**（fail-visible，禁静默丢回调）——需要 typed 拒绝的调用方走
    /// [`Scheduler::try_after`]。
    pub fn after(
        &self,
        delay: Duration,
        task: impl FnOnce() + Send + Sync + 'static,
    ) -> Result<TaskHandle, Closed> {
        match self.try_after(delay, task) {
            Ok(handle) => Ok(handle),
            Err(AdmissionError::Closed) => Err(Closed),
            // 触顶 = 过载（fail-visible）：禁静默丢回调（issue#58）——typed
            // 拒绝面走 `try_after`/`try_every`。
            Err(AdmissionError::Full) => self.panic_capacity_full(),
        }
    }

    /// 登记周期任务：首火在 `period` 后（非注册即火），此后按锚定周期重臂
    /// （超载退化固定延迟，无补发——模块头注「every 语义」节）。
    ///
    /// **点火前提（防静默）**：同 [`Scheduler::after`]——注册仅入堆，需
    /// [`Scheduler::spawn_worker`]（生产）或 [`Scheduler::tick`]（确定性测试），
    /// 否则**永不点火**且 `Ok` 无提示。
    ///
    /// # Panics
    ///
    /// `period` 为零：零周期=忙等风暴，fail-closed 拒绝（RetryPolicy 零退避
    /// 同款）。
    ///
    /// 触顶（[`Scheduler::set_capacity`] 配了上界且活跃注册数达上界）：
    /// **panic**（fail-visible，禁静默丢回调）——需要 typed 拒绝的调用方走
    /// [`Scheduler::try_every`]。
    pub fn every(
        &self,
        period: Duration,
        task: impl Fn() + Send + Sync + 'static,
    ) -> Result<TaskHandle, Closed> {
        match self.try_every(period, task) {
            Ok(handle) => Ok(handle),
            Err(AdmissionError::Closed) => Err(Closed),
            // 触顶 = 过载（fail-visible）：禁静默丢回调（issue#58）——typed
            // 拒绝面走 `try_after`/`try_every`。
            Err(AdmissionError::Full) => self.panic_capacity_full(),
        }
    }
    /// 登记一次性任务（typed 拒绝面，issue#58）：容量触顶 ⇒
    /// [`AdmissionError::Full`]（任务**不入堆**，不部分插入，禁静默丢回调）；
    /// 关闸 ⇒ [`AdmissionError::Closed`]。
    ///
    /// 与 [`Scheduler::after`] 的差别只在拒绝面：`after` 的错误类型是既有
    /// 的 `Closed`（公开面不变），触顶时 **panic**（fail-visible）⇒ 需要
    /// typed 拒绝的调用方走本方法。
    pub fn try_after(
        &self,
        delay: Duration,
        task: impl FnOnce() + Send + Sync + 'static,
    ) -> Result<TaskHandle, AdmissionError> {
        self.register(
            delay,
            TaskKind::Once(std::sync::Mutex::new(Some(Box::new(task)))),
        )
    }

    /// 登记周期任务（typed 拒绝面，issue#58）：语义同 [`Scheduler::try_after`]。
    ///
    /// # Panics
    ///
    /// `period` 为零：零周期=忙等风暴，fail-closed 拒绝。
    pub fn try_every(
        &self,
        period: Duration,
        task: impl Fn() + Send + Sync + 'static,
    ) -> Result<TaskHandle, AdmissionError> {
        assert!(
            period > Duration::ZERO,
            "every 零周期=忙等风暴，fail-closed 拒绝（RetryPolicy 零退避同款）"
        );
        self.register(
            period,
            TaskKind::Every {
                period,
                fire: Box::new(task),
            },
        )
    }
    /// 触顶 fail-visible（issue#58）：既有 `after`/`every` 的错误类型是
    /// `Closed`（公开面不变）⇒ 触顶只能 panic（禁静默丢回调）；typed 拒绝
    /// 面走 `try_after`/`try_every`。
    fn panic_capacity_full(&self) -> ! {
        panic!(
            "scheduler registration capacity exhausted (capacity={} live={})：\
             需要 typed 拒绝请用 try_after/try_every",
            self.shared.capacity.load(AtomicOrd::SeqCst),
            self.shared.live.load(AtomicOrd::SeqCst),
        );
    }

    /// 活跃注册数上限（issue#58）：`cap` = 未退役注册数上限；**0 = 无界**
    /// （默认形态——不盲设有界默认值；#56 已评审并拍板保持无界 2026-11-23，
    /// 见 `docs/reference.md` §资源上限与默认值的决定记录）。
    ///
    /// 计数口径（含什么、不含什么）：
    ///
    /// - **含**：堆内待执行条目；**执行中**的周期任务（它仍持有一条注册，
    ///   除非被取消否则会被重臂）；
    /// - **不含**：已点火 / 已取消 / 已 panic 退役的条目（额度已释放）；
    /// - **≠ `heap.len()`**：堆内还含已取消的惰性墓碑（#52 清扫前）。
    ///
    /// 与 `SyncStore::set_capacity` 同款口径（0 = 无界）；调低到当前活跃数
    /// 以下不驱逐既有注册，只让后续注册被拒。
    ///
    /// **只约束任务注册，不约束 worker 数**（G29-D10）：worker 由
    /// [`Scheduler::spawn_worker`] 宿主自控（可多起、无共享上限）。
    ///
    /// # 与注册的线性化（issue#95）
    ///
    /// **线性化点 = `state` 锁内的发布**：本方法先取状态锁再写新值，而
    /// `Scheduler::register` 在**同一把锁**内读 cap 并完成检查 + 入堆 ⇒ 二者
    /// 只有两种合法先后（不存在「注册读了旧 cap、本方法先返回、该注册随后仍按
    /// 旧 cap 成功」的交错）：
    ///
    /// - 注册先得锁：该次按**旧** cap 判定并入堆，本方法随后返回——它线性化在
    ///   本方法之前，**不被回溯取消/驱逐**（即使此刻 `live_registrations() > cap`）。
    /// - 本方法先得锁：其后所有注册按**新** cap 判定。
    ///
    /// **扩容与 `0`（无界）对后续注册立即生效**。退役 / 取消路径仍经 `live` 的
    /// 原子 CAS 释放额度、**不取状态锁**，故本方法不新增锁序边（状态锁零嵌套）。
    pub fn set_capacity(&self, cap: usize) {
        let _state = lock(&self.shared.state);
        self.shared.capacity.store(cap, AtomicOrd::SeqCst);
    }

    /// 当前活跃注册数上限（0 = 无界）。
    pub fn capacity(&self) -> usize {
        self.shared.capacity.load(AtomicOrd::SeqCst)
    }

    /// 活跃注册数（issue#58 诊断面）：未退役的注册数（口径见
    /// [`Scheduler::set_capacity`]）。
    pub fn live_registrations(&self) -> usize {
        self.shared.live.load(AtomicOrd::SeqCst)
    }

    /// 物理堆条目数（**含惰性墓碑**；#251 诊断面）：`heap_len() -
    /// live_registrations()` = 墓碑 GC 债——阈值清扫（#52：绝对下限
    /// 16 + 占比 1/4）回收前后的观察口。保留上界的机制与摊还论证见模块头注
    /// 「惰性墓碑 + 阈值清扫」节：稳态墓碑 ≤ 堆 1/4（每次清扫按真实占比
    /// 重建）+ 绝对下限 16 + 距上次驱动的取消突发；重建把堆缩到只含
    /// PENDING 条目，摘除批在状态锁外析构。
    pub fn heap_len(&self) -> usize {
        lock(&self.shared.state).heap.len()
    }

    /// 因容量上界被拒的注册次数（issue#58 诊断面；累计；闸关拒发不计入）。
    pub fn rejected_registrations(&self) -> u64 {
        self.shared.rejected.load(AtomicOrd::SeqCst)
    }

    /// 注册内窥（after/every 共用）：deadline 锁外合成（时钟锁与状态锁零
    /// 嵌套，序=state→clock 单向），入堆+序号在锁内。
    fn register(&self, delay: Duration, kind: TaskKind) -> Result<TaskHandle, AdmissionError> {
        // deadline 锁外合成：时钟锁与状态锁零嵌套（序=state→clock 单向）。
        let now = self.shared.clock.now_instant();
        let deadline = now
            .checked_add(delay)
            .expect("注册 deadline 溢出 Instant 表示范围（clock.rs armor 同款 fail-closed）");
        #[cfg(feature = "log-embed")]
        let kind_name = task_kind_name(&kind);
        let cell = Arc::new(TaskCell {
            state: AtomicU8::new(PENDING),
            kind,
        });
        let seq;
        {
            let mut s = lock(&self.shared.state);
            if s.closed {
                // 异常路径（拒绝）：先放锁再发事件（订阅方 IO 不持锁）。
                drop(s);
                embed_event!(warn, target: "skeleton::scheduler::register", kind = kind_name, reason = "closed");
                return Err(AdmissionError::Closed);
            }
            // 有界准入（#58）：活跃注册数达上界 ⇒ 显式拒绝，任务**不入堆**
            // （不部分插入）。检查与计数同在状态锁内 ⇒ 并发注册不越上界。
            let cap = self.shared.capacity.load(AtomicOrd::SeqCst);
            // 测试停靠点（issue#95）：已按旧 cap 裁决、入堆尚未提交——
            // `set_capacity` 此刻只能被状态锁挡住。
            #[cfg(test)]
            self.shared.register_gate.park();
            if cap > 0 && self.shared.live.load(AtomicOrd::SeqCst) >= cap {
                drop(s);
                self.shared.rejected.fetch_add(1, AtomicOrd::SeqCst);
                embed_event!(warn, target: "skeleton::scheduler::register", kind = kind_name, reason = "capacity_full");
                return Err(AdmissionError::Full);
            }
            seq = s.next_seq;
            s.next_seq += 1;
            s.heap.push(Reverse(Entry {
                deadline,
                seq,
                task: Arc::clone(&cell),
            }));
            // 额度占用：注册成功即占一条（退役时恰好释放一次，#58）。
            self.shared.live.fetch_add(1, AtomicOrd::SeqCst);
        }
        // Z 站点 1：State 已释放后取 Gate（generation++ + ≤2 定向 unpark）。
        // 唤醒必须先于 host telemetry（订阅方 IO 不挡 mandatory wakeup）。
        notify_four_sites(&self.shared);
        embed_event!(debug, target: "skeleton::scheduler::register", seq = seq, kind = kind_name, delay_ms = crate::retry::telemetry_ms(delay));
        Ok(TaskHandle {
            cell,
            armed: true,
            sched: Arc::downgrade(&self.shared),
        })
    }

    /// 确定性内核：点火全部到期任务（`deadline <= now`，按注入钟口径），
    /// 返回实际点火数（惰性墓碑不计）。回调在调用线程**锁外**执行（重入
    /// 安全）；回调内推进虚拟钟（MockClock）⇒ 后续到期条目同轮继续火。
    pub fn tick(&self) -> usize {
        // 墓碑清扫（#52）：取消密集时把堆内已取消条目提前回收（不等原
        // deadline）；阈值未达 ⇒ O(1) 早退。
        self.reclaim_cancelled();
        let mut fired = 0;
        loop {
            // 每轮重读 now：回调内推进虚拟钟（MockClock）⇒ 后续到期条目同轮续火。
            let now = self.shared.clock.now_instant();
            let entry = {
                let mut s = lock(&self.shared.state);
                match s.heap.peek() {
                    Some(Reverse(e)) if e.deadline <= now => {
                        s.heap.pop().expect("peek 刚确认非空").0
                    }
                    _ => return fired,
                }
            };
            if self.fire(entry, now) {
                fired += 1;
            }
        }
    }

    /// 点火单条目（调用方已出堆）：锁外执行回调，锁内做终态/重臂裁决。
    /// 返回是否实际执行（出堆前已 cancel 的惰性墓碑=静默丢弃不执行）。
    fn fire(&self, entry: Entry, _now: Instant) -> bool {
        // 惰性墓碑：出堆前已 cancel（state 终态）⇒ 静默丢弃不执行。
        if entry.task.state.load(AtomicOrd::SeqCst) != PENDING {
            embed_event!(debug, target: "skeleton::scheduler::fire", seq = entry.seq, skipped = true);
            return false;
        }
        #[cfg(feature = "log-embed")]
        let kind_name = task_kind_name(&entry.task.kind);
        // 点火事件在终态/重臂裁决**之后**发（#221 §3.1：pop 与回调执行之间
        // 不发事件）——时序订阅方不得插进出堆与回调之间。
        match &entry.task.kind {
            TaskKind::Once(run) => {
                // take 后锁外执行：回调体已消费，双执行结构性排除。
                let taken = run.lock().unwrap_or_else(PoisonError::into_inner).take();
                let callback_panicked = if let Some(run) = taken {
                    if catch_unwind(AssertUnwindSafe(run)).is_err() {
                        self.shared.panics.fetch_add(1, AtomicOrd::SeqCst);
                        true
                    } else {
                        false
                    }
                } else {
                    false
                };
                // 终态 DONE：此后 cancel 返 false（测试 cancel_after_fire）。
                // 退役赢家释放额度（#58，恰好一次）：CAS 失败 = 检查-执行
                // 窗口内被 cancel ⇒ 额度已由取消方释放。
                self.shared.retire(&entry.task, DONE);
                if callback_panicked {
                    // The live slot is released before invoking the host subscriber.
                    embed_event!(warn, target: "skeleton::scheduler::fire", seq = entry.seq, kind = kind_name, reason = "panic");
                }
                // CAS 失败=检查-执行窗口内被 cancel：本次照跑（文档化语义）。
            }
            TaskKind::Every { period, fire } => {
                if catch_unwind(AssertUnwindSafe(fire)).is_err() {
                    // panic 摘除不再臂（JDK 语义）；留痕 fail-visible。
                    self.shared.panics.fetch_add(1, AtomicOrd::SeqCst);
                    // 退役（不再臂）⇒ 释放额度（#58，恰好一次）。
                    self.shared.retire(&entry.task, DONE);
                    embed_event!(warn, target: "skeleton::scheduler::fire", seq = entry.seq, kind = kind_name, reason = "panic");
                } else {
                    // 重臂锚取回调完成后的当前时刻：超载（完成时已越下锚）⇒
                    // 改锚退化固定延迟，无补发（D14 防线）。
                    let now = self.shared.clock.now_instant();
                    let next = rearm_deadline(entry.deadline, *period, now);
                    // 异常路径（超载退化重臂）：下锚已被完成时刻越过（或锚溢出）
                    // ⇒ 周期语义降级为固定延迟，留痕。
                    #[cfg(feature = "log-embed")]
                    let overloaded = entry
                        .deadline
                        .checked_add(*period)
                        .is_none_or(|anchor| anchor <= now);
                    // 锁内裁决重臂：close 或执行中 cancel 赢了 ⇒ 摘除。
                    // 残余窗口（裁决后 cancel 落地）由惰性墓碑兜底：取消成功，
                    // 该条目到点被墓碑逻辑吃掉。
                    let mut s = lock(&self.shared.state);
                    if s.closed || entry.task.state.load(AtomicOrd::SeqCst) != PENDING {
                        drop(s);
                        // 退役（关闸或执行中取消 ⇒ 不再重臂）⇒ 释放额度（#58）：
                        // CAS 赢家释放（取消已赢 ⇒ 额度已由取消方释放）。
                        self.shared.retire(&entry.task, DONE);
                    } else {
                        s.heap.push(Reverse(Entry {
                            deadline: next,
                            seq: entry.seq,
                            task: Arc::clone(&entry.task),
                        }));
                        drop(s);
                        // Z 站点 4（R3/R4 强制通知义务，§3.4）：重臂 push 可能使
                        // 空堆转非空（或提前新观察者的锚），必须 Gate 通知 owner/backup
                        // （worker 侧 self-exclusion 只豁免冗余 unpark(self)，不豁免 gen++）。
                        notify_four_sites(&self.shared);
                        // Publish the new heap entry before invoking the host subscriber.
                        #[cfg(feature = "log-embed")]
                        if overloaded {
                            embed_event!(warn, target: "skeleton::scheduler::fire", seq = entry.seq, kind = kind_name, reason = "overload_rearm", period_ms = crate::retry::telemetry_ms(*period));
                        }
                    }
                }
            }
        }
        embed_event!(debug, target: "skeleton::scheduler::fire", seq = entry.seq, kind = kind_name);
        true
    }

    /// 最近到期时刻（堆顶，**含惰性墓碑**——公共面口径：堆顶原样可见，
    /// 空堆 None）。
    ///
    /// 驱动面用「跳过堆顶墓碑」的口径（内部 park 锚计算）：墓碑不是有效
    /// deadline，驱动不该为它多醒一拍——两口径的差异是刻意的（公共面答
    /// 「堆顶是什么」，驱动面答「下一个要醒的 deadline」）。
    pub fn next_deadline(&self) -> Option<Instant> {
        let s = lock(&self.shared.state);
        s.heap.peek().map(|Reverse(e)| e.deadline)
    }
    /// 驱动 park 锚（#52）：堆顶若是被取消的墓碑 ⇒ 跳过并即时回收——墓碑
    /// 不是有效 deadline，驱动不该为它多醒一拍（取消最早 deadline 后驱动
    /// 须重算 park 锚）。
    ///
    /// 与公共面 [`Scheduler::next_deadline`] 的口径差异是刻意的：公共面
    /// 答「堆顶是什么」（含惰性墓碑），本方法答「下一个要醒的 deadline」。
    fn next_pending_deadline(&self) -> Option<Instant> {
        self.prune_top_tombstones();
        let s = lock(&self.shared.state);
        #[cfg(test)]
        self.shared.z_test.fault_check(3, 1, "L3_FAULT_ANCHOR");
        let d = s.heap.peek().map(|Reverse(e)| e.deadline);
        drop(s);
        #[cfg(test)]
        self.shared.z_test.fault_check(3, 0, "L3_FAULT_ANCHOR");
        d
    }

    /// 堆顶墓碑清扫（PM-F1）：State **单锁** CS 内一次只 pop 一个墓碑到局部
    /// `Option<Entry>`（不建临时 Vec、零分配），释放 State 后才 `drop(entry)`
    /// 析构用户捕获物，再重查堆顶直至非墓碑。供进 Gate 前的 pre-step 调用，
    /// 使 Gate⊃State 段内绝无任何临时 Vec 分配与墓碑析构。
    fn prune_top_tombstones(&self) {
        loop {
            let tombstone = {
                let mut s = lock(&self.shared.state);
                let is_tombstone = s
                    .heap
                    .peek()
                    .is_some_and(|Reverse(e)| e.task.state.load(AtomicOrd::SeqCst) != PENDING);
                if is_tombstone {
                    s.heap.pop().map(|Reverse(e)| e)
                } else {
                    None
                }
            };
            match tombstone {
                Some(entry) => drop(entry),
                None => break,
            }
        }
    }

    /// 关闸：此后注册显式 `Err(Closed)`；清空 pending（全部标 Cancelled，
    /// 句柄侧可见）；在途回调跑完为止。幂等。
    ///
    /// **close 返回即完成，不等待在途回调**（admission/queued-task barrier，
    /// 不是 in-flight completion barrier，G29-D3）：已出堆条目不在堆内，
    /// close 不追踪、不等待它们，回调照常跑完（同步代码无中断面）。驱动
    /// 线程随之退出（[`WorkerHandle::join`] 只 join 自己的线程）。
    ///
    /// **Z Gate 广播（P5′）**：先在 Wake Gate CS 内置 `closed_g=true` 并对
    /// `timer_owner` 与全部 `waiters` 摘除槽位 + 定向 unpark（含 `backup` 清账），
    /// **释放 Gate 后**再取 State 锁关闸清堆（Gate 恒先于 State，无 ABBA）。
    /// 不 join、不等在途回调（G29-D3/D4/D5 保持）；回调内重入合法（幂等）。
    pub fn close(&self) {
        {
            let mut g = lock_gate(&self.shared.gate);
            if !g.closed_g {
                g.closed_g = true;
                if let Some(owner) = g.timer_owner.take() {
                    unpark_node(&owner);
                }
                while let Some(w) = g.waiters.pop() {
                    w.wait_slot.store(SLOT_NONE, AtomicOrd::Relaxed);
                    unpark_node(&w);
                }
                g.backup = None;
                g.owner_armed = false;
            }
        }
        let drained = {
            let mut s = lock(&self.shared.state);
            if s.closed {
                return; // 幂等
            }
            s.closed = true;
            // 清 pending：堆内全部标 Cancelled（句柄侧可见）；已出堆在途条目
            // 不在堆里，回调跑完为止（同步代码无中断面）。
            let drained = std::mem::take(&mut s.heap);
            // 堆已清空：扫描纪元推进到当前取消代数（同一临界区内发布 ⇒
            // 关闸后没有残留墓碑可扫，也不为关闸前的取消白扫空堆）。
            s.scanned_epoch = self.shared.cancel_epoch.load(AtomicOrd::SeqCst);
            drained
        };
        #[cfg(feature = "log-embed")]
        let cleared = drained.len() as u64;
        for Reverse(e) in drained {
            // 全部标 Cancelled（句柄侧可见）；退役赢家释放额度（#58，
            // 恰好一次）。退役与析构均在状态锁外。
            self.shared.retire(&e.task, CANCELLED);
        }
        // 终态（close）：清 pending 计数留痕；幂等重入（已 closed 早退）不发。
        embed_event!(info, target: "skeleton::scheduler::close", cleared = cleared);
    }
    /// 墓碑清扫（#52 阈值策略；#109/#123 触发面 =「取消代数 + 扫描纪元」）：
    /// 已取消但仍在堆内的条目在原 deadline 之前被回收。
    ///
    /// 触发面不看计数器，看**上次扫描以来落地的取消次数**：锁内取
    /// `cancel_epoch` 快照，`快照 - scanned_epoch` 达绝对下限
    /// [`TOMBSTONE_FLOOR`] 才扫一遍堆，统计**真实**仍在堆内的墓碑数；
    /// 真实数同时满足绝对下限与比例阈值（墓碑数 × [`TOMBSTONE_RATIO`] ≥ 堆
    /// 条目数）才重建堆。自然弹出不递减任何计数——下次扫描按堆内实况重算
    /// （#123）。
    ///
    /// 扫描纪元在**锁内**发布（`scanned_epoch = 快照`）：落在快照之后的取消
    /// 推进了 `cancel_epoch`，仍比已发布的扫描新 ⇒ 强制下次再扫，绝不被归零
    /// 抹掉（#109）。取消提交本身 O(1)：递增 `cancel_epoch` + Gate 有界通知，
    /// 不取 State 锁、不扫堆（Gate `generation` 与 `cancel_epoch` 账本独立）。
    ///
    /// 清扫在状态锁内重建堆（只保留 PENDING 条目），被摘条目**移出锁外**
    /// 析构（回调捕获的析构不得在堆锁内跑）。返回被回收的条目数。
    fn reclaim_cancelled(&self) -> usize {
        let removed = {
            let mut s = lock(&self.shared.state);
            #[cfg(test)]
            self.shared.z_test.fault_check(1, 1, "L3_FAULT_RECLAIM");
            // 快照在锁内取：其后落地的取消会推进 cancel_epoch ⇒ 比本快照新。
            let snapshot = self.shared.cancel_epoch.load(AtomicOrd::SeqCst);
            // wrapping_sub：单调代数只会在 u64 回绕（不可达）时倒挂，且方向是
            // 「多扫一次」而非漏扫——fail-safe 侧。
            if snapshot.wrapping_sub(s.scanned_epoch) < TOMBSTONE_FLOOR as u64 {
                return 0; // O(1) 早退：上次扫描以来新取消未达下限
            }
            // 锁内只读扫描：堆内容在本临界区内稳定（自然弹出同样持此锁）。
            // 谓词取 != PENDING（终态即墓碑），不依赖取消代数是否精确。
            let resident = s
                .heap
                .iter()
                .filter(|Reverse(e)| e.task.state.load(AtomicOrd::SeqCst) != PENDING)
                .count();
            #[cfg(test)]
            self.shared
                .z_test
                .tombstone_scans
                .fetch_add(1, AtomicOrd::Relaxed);
            // 扫描纪元在锁内发布：本次扫描已计入快照之前的全部取消。
            s.scanned_epoch = snapshot;
            let total = s.heap.len();
            if resident < TOMBSTONE_FLOOR || resident.saturating_mul(TOMBSTONE_RATIO) < total {
                return 0; // 真实墓碑不足以抵消 O(n) 重建成本
            }
            // 重建堆：只保留 PENDING 条目（取消/终态条目即刻回收）。
            let old = std::mem::take(&mut s.heap);
            let mut kept = Vec::with_capacity(old.len());
            let mut removed = Vec::new();
            for Reverse(e) in old {
                if e.task.state.load(AtomicOrd::SeqCst) == PENDING {
                    kept.push(Reverse(e));
                } else {
                    removed.push(e);
                }
            }
            s.heap = BinaryHeap::from(kept);
            #[cfg(test)]
            self.shared
                .z_test
                .rebuild_scans
                .fetch_add(1, AtomicOrd::Relaxed);
            // 测试停靠点（#109）：重建已定稿、纪元已发布、尚未解锁——此刻
            // 落地的取消会被本次扫描漏计，只能靠代数留痕促成下次再扫。
            #[cfg(test)]
            self.shared.reclaim_gate.park();
            removed
        };
        let reclaimed = removed.len();
        // 锁外析构：捕获闭包的析构不得持堆锁（issue#52 硬要求）。
        drop(removed);
        // 本行仅在重建出口可达：进入前提 `resident >= TOMBSTONE_FLOOR`（16）且任务状态
        // 单向不可逆（PENDING 只减不增）⇒ `reclaimed >= 16 > 0` 恒成立。故直接通知，
        // 不写多余 `if reclaimed > 0`（行为恒等且消除不可区分的等价比较变异）。
        // 早退的 0 回收扫描在上面已提前 `return 0`，走不到这里。
        notify_four_sites(&self.shared);
        #[cfg(feature = "log-embed")]
        embed_event!(debug, target: "skeleton::scheduler::fire", reclaimed = reclaimed as u64);
        reclaimed
    }

    pub fn is_closed(&self) -> bool {
        lock(&self.shared.state).closed
    }

    /// 点火/驱动 catch_unwind 命中计数（fail-visible 留痕读侧；正常零）。
    ///
    /// 计入范围（G29-D6）：L1 fire 层的 callback panic + L2 驱动循环对 `fire`
    /// 点火驱动段的兜底 catch（L2 命中计 1 后做 P6′ 交接并正常退出线程）。
    /// **不计入** L3 循环其余框架步骤（`reclaim_cancelled`、锚计算、时钟取样、
    /// H1–H5 握手/park）的 panic——那些先 P6′ 交接再沿 OS 线程原 payload unwind，
    /// 经 [`WorkerHandle::join`] 原样重抛；丢弃句柄（Drop detach）时不可观察。
    pub fn panic_count(&self) -> u64 {
        self.shared.panics.load(AtomicOrd::SeqCst)
    }

    /// 驱动线程主循环走过圈数（零自旋证据读侧：idle park 时圈数静止）。
    pub fn worker_passes(&self) -> u64 {
        self.shared.worker_passes.load(AtomicOrd::SeqCst)
    }

    /// 起驱动线程（生产形态）：Z Owner+Backup 观察者协议（park/park_timeout
    /// 零自旋），到期领取与交接执行。可多起（互抢 pop，典型 1 个）：
    /// 每个 worker 有自己的停信标——丢弃一个 [`WorkerHandle`] 只停它自己，
    /// 不关闸、不影响其余 worker 与既有登记（#72）。
    ///
    /// **无 worker 态**：所有句柄都丢弃而调度器仍开放时，注册继续入堆但不再
    /// 点火，直到再起 worker 或显式 [`Scheduler::close`]。
    ///
    /// MockClock 时间不自动流动，驱动线程对其无意义——确定性测试走
    /// [`Scheduler::tick`]。**配对约束（G29-D11）**：`MockClock + tick`、
    /// `SystemClock + worker`；禁止虚拟钟 + 真实 park worker 组合（park 是
    /// 真实 OS 等待，虚拟钟不随它流动）。若未来需要虚拟钟 worker，须
    /// clock 提供 wait/notify 驱动接口，不得混用 OS timeout。
    ///
    /// # Panics
    ///
    /// OS 线程创建失败（PID/线程数限额、内存压力等）：**带因 panic**，消息含
    /// 底层 `io::Error` 及其 `kind`。需要恢复面（失败后退回显式
    /// [`Scheduler::tick`] 确定性内核，或把错误传播给宿主启动流程）的调用方走
    /// [`Scheduler::try_spawn_worker`]。
    ///
    /// 内部 worker 身份标识空间耗尽（`ErrorKind::Other`）同样走带因 panic
    /// （消息含固定耗尽说明，可与 OS 创建失败区分），绝不回绕复用身份。
    pub fn spawn_worker(self: &Arc<Self>) -> WorkerHandle {
        self.try_spawn_worker().unwrap_or_else(|err| {
            panic!(
                "scheduler worker thread spawn failed (kind: {:?}): {err}——生产驱动未启动；\
                 需要可恢复错误面请用 try_spawn_worker",
                err.kind()
            )
        })
    }

    /// 起驱动线程（错误面可观察版，issue#87）：语义同
    /// [`Scheduler::spawn_worker`]，但 OS 线程创建失败**原样返回**
    /// `io::Error`（不改写 `kind`、不 panic）。
    ///
    /// 失败**零残留**：只有 OS 线程创建成功才构造 [`WorkerHandle`]——不遗留
    /// 停信标、`JoinHandle` 或对 `Scheduler` 的额外所有权；调度器保持开放、
    /// 注册照常受理、显式 [`Scheduler::tick`] 的确定性内核照常点火（启动失败
    /// 不污染内核，也绝不假装「生产调度已启动」）。
    ///
    /// 典型处理：记录错误后退回 `tick()` 驱动，或向宿主启动流程传播。
    ///
    /// **close 语义（G29-D5，决策 A）**：本方法是纯 OS 线程创建——不在创建前
    /// 检查 `closed`；close 后调用仍返回 `Ok(WorkerHandle)`（worker 首轮发现
    /// 关闸即退出空转），`Ok` **不承诺**「driver 已启动可处理任务」；close 与
    /// spawn 并发同理（check-spawn race 不消除，worker 同样空转即退）。
    ///
    /// # Errors
    ///
    /// - OS 线程创建失败：原样返回 OS `io::Error`（不改写 `kind`）。已预留的内部
    ///   worker 标识**不回滚不复用**（有意留出空洞，防并发复用竞态）。
    /// - 内部 worker 身份标识空间耗尽：返回 `ErrorKind::Other`（固定消息
    ///   `"scheduler internal worker id space exhausted"`），发生在任何节点/闭包/OS
    ///   线程创建之前——不建线程、不进 Gate、不改 open/closed 状态；已有 worker 与
    ///   显式 [`Scheduler::tick`] 照常可用。内部标识永不回绕、永不复用（即使调度器
    ///   已 close，耗尽仍优先返回本错误且不创建线程）。
    pub fn try_spawn_worker(self: &Arc<Self>) -> std::io::Result<WorkerHandle> {
        // 闭包持 `Arc<Scheduler>` + 本 worker 的 `Arc<WorkerNode>`；`WorkerNode`
        // 不含 `Arc<Scheduler>`/`Arc<Shared>` 反向引用，spawn 失败时闭包随 std
        // 丢弃 ⇒ 节点随之释放且从未进过 Gate（失败零残留，调度器仍开放）。
        // ID 预留先于节点/闭包/OS 线程创建：耗尽直接 Err（零副作用）；OS spawn 失败则有意留空洞。
        let id = allocate_worker_id_checked(&self.shared.next_worker_id)?;
        let node = Arc::new(WorkerNode::new(id));
        let stop = Arc::clone(&node.stop);
        let body = Box::new({
            let sched = Arc::clone(self);
            let node = Arc::clone(&node);
            move || worker_loop(sched, node)
        });
        let thread = (self.shared.spawn)(WORKER_THREAD_NAME, body)?;
        Ok(WorkerHandle {
            thread: Some(thread),
            sched: Arc::clone(self),
            stop,
            node,
        })
    }
}

/// 周期重臂锚：`prev + period`（锚定零漂移）；已越锚（超载）则 `now +
/// period`（退化固定延迟，无补发——D14 防线）。
fn rearm_deadline(prev: Instant, period: Duration, now: Instant) -> Instant {
    match prev.checked_add(period) {
        // 锚定周期（零漂移）：下锚尚未被完成时刻越过。
        Some(next) if next > now => next,
        // 超载（已越锚/溢出）：改锚完成时刻 + period，退化固定延迟。
        _ => now
            .checked_add(period)
            .expect("周期重臂溢出 Instant 表示范围（clock.rs armor 同款 fail-closed）"),
    }
}

/// 任务句柄：RAII cancel（Drop 即静默取消——语义同 [`TaskHandle::cancel`] 但不发
/// 任何 tracing 事件）+ 幂等。
///
/// 非 `Clone`（Clone + Drop-cancel = 意外取消陷阱）；fire-and-forget 走
/// [`TaskHandle::detach`]。`Send + Sync`（任意线程取消）。
pub struct TaskHandle {
    cell: Arc<TaskCell>,
    /// Drop-cancel 开关（#55）：detach 置 false ⇒ Drop 只释放 Arc 不
    /// 取消——「抑制 cancel 语义」与「释放所有权」解耦，TaskCell 不泄漏。
    armed: bool,
    /// 调度器弱引用（#52）：取消路径据此释放额度（#58）、登记墓碑并唤醒
    /// 驱动线程——弱引用 ⇒ 不构成引用环（调度器释放后任务胞随之回收）。
    sched: Weak<Shared>,
}

impl TaskHandle {
    /// 取消：线性化点=状态 CAS。返回是否由本次调用完成取消（幂等：已
    /// Cancelled/Done 返 false）。已出堆条目检查-执行窗口内落地的取消不可
    /// 撤（本次照跑，模块头注「cancel 线性化点」节）；执行中取消 ⇒ 周期
    /// 任务不再重臂。
    ///
    /// **承诺边界（G29-D2）**：`true` = 成功阻止未来 rearm/dispatch；若
    /// fire 已过 PENDING 预检，已提交的这次 callback 不可撤——会在 cancel
    /// 返回后才进入用户代码（非中断语义；强取消需 RUNNING 态 + 协作
    /// cancellation token，本件不承诺线程级中断）。
    ///
    /// **Z 同步合同（§9.1/9.2）**：O(1) 提交 + 有界 Wake Gate 同步——TaskCell CAS
    /// （锁外）→ 赢后 `cancel_epoch.fetch_add`（锁外，#109 账本独立）→ Gate CS
    /// `generation++` + ≤2 定向 unpark（worker 重入时 self-exclusion 只免冗余
    /// unpark(self)）。**不取 State 锁、不扫堆、无分配**（非 lock-free / 非 zero-lock）。
    /// 显式调用发 `skeleton::scheduler::cancel` 埋点事件；[`Drop`] 走同一取消
    /// 语义但**不发任何事件**（宿主 subscriber 回调不得在析构里同步执行）。
    pub fn cancel(&self) -> bool {
        self.cancel_inner(true)
    }

    /// 取消主体：唯一区别是 `emit`——`false` 为 Drop 静默路径。事件在状态
    /// 锁外发射（订阅方 IO 不持锁）。
    fn cancel_inner(&self, emit: bool) -> bool {
        // feature 关时宏消除，emit 无读者（别用 allow 压，显式消费）。
        #[cfg(not(feature = "log-embed"))]
        let _ = emit;

        let cancelled = match self.sched.upgrade() {
            Some(shared) => {
                // 退役（PENDING→CANCELLED）：CAS 赢家释放额度（#58，恰好一次）。
                let won = shared.retire(&self.cell, CANCELLED);
                if won {
                    // 取消代数（#109/#123）：O(1) 递增（不摘堆、不取 State 锁、
                    // 不扫堆）——清扫按「代数差 + 扫描纪元」决定是否扫堆。
                    // 与 Gate generation 严格分账，绝不互相吞并。
                    shared.cancel_epoch.fetch_add(1, AtomicOrd::SeqCst);
                    // Z 站点 2（cancel 赢家）：Gate generation++ + ≤2 定向 unpark。
                    notify_four_sites(&shared);
                }
                won
            }
            None => {
                // 调度器已释放（无共享状态可退）⇒ 仅置位（额度随调度器消失）。
                self.cell
                    .state
                    .compare_exchange(PENDING, CANCELLED, AtomicOrd::SeqCst, AtomicOrd::SeqCst)
                    .is_ok()
            }
        };
        if emit {
            embed_event!(debug, target: "skeleton::scheduler::cancel", cancelled = cancelled);
        }
        cancelled
    }

    /// 消费句柄且不触发 Drop-cancel（fire-and-forget 逃生门）。
    ///
    /// **不泄漏**（#55）：取消语义与所有权释放解耦——只置 `armed=false`
    /// （Drop 不再 cancel），`Arc<TaskCell>` 照常释放。此前用
    /// `mem::forget` 抑制 cancel，连带永久泄漏 TaskCell 分配（周期任务的
    /// 回调与捕获图随之永久留存）。
    pub fn detach(mut self) {
        self.armed = false;
    }
}

impl Drop for TaskHandle {
    fn drop(&mut self) {
        // 仅 armed 才取消：detach 置 armed=false ⇒ 只释放 Arc，不取消。
        // 析构路径不发 tracing 事件（#221 §2.5）：宿主 subscriber 回调不得在
        // Drop 内同步执行。
        if self.armed {
            let _ = self.cancel_inner(false);
        }
    }
}

/// 驱动线程句柄：[`WorkerHandle::join`] = close（scheduler-wide 关闸）+ 等线程
/// 退出（优雅停机）；丢弃句柄（Drop）= 只请求**本 worker** 停机、不 join、
/// 不关闸（#72）。
///
/// 多 worker 下丢一个句柄只停它自己：其余 worker 与既有登记照常。所有句柄都
/// 丢弃而调度器仍开着时，注册继续入堆但不再点火，直到再
/// [`Scheduler::spawn_worker`] 或显式 [`Scheduler::close`]（显式状态，不是
/// 泄漏）。
///
/// **join 不是 join-all（G29-D3）**：确认全部 worker 终止必须逐个 join
/// 所有句柄；任何一个 [`WorkerHandle::join`] 只等待它自己的线程。
///
/// 句柄**只在 OS 线程创建成功时存在**（issue#87）：[`Scheduler::try_spawn_worker`]
/// 失败原样返回 `io::Error`、不产出半构造句柄，故不存在「有句柄没线程」的态。
pub struct WorkerHandle {
    /// Option 化：`join` 需把 JoinHandle 移出（类型有 Drop impl 时禁止
    /// 移出字段）；`None` = 已 join。
    thread: Option<JoinHandle<()>>,
    sched: Arc<Scheduler>,
    /// per-worker 停信标（#72，与 `node.stop` 同一 `Arc`）：P4′ 在 Gate CS 内置位
    /// 并定向 unpark ⇒ 本 worker 退出；与调度器的 `closed` 闸解耦。
    stop: Arc<AtomicBool>,
    /// 本 worker 的 Z 路由节点（供 Drop P4′ O(1) 摘槽）；持有 Arc 不构成
    /// 循环引用（`WorkerNode` 不持有 `Scheduler`/`Shared`）。
    node: Arc<WorkerNode>,
}

impl WorkerHandle {
    /// 优雅停机：close（scheduler-wide 关闸+清 pending）+ 等**本 handle
    /// 自己的**驱动线程退出（含等本线程正在跑的回调跑完，G29-D3）。
    /// 多 worker 下其余线程会被 close 唤醒退出，但**不被本 join 等待**
    /// ——join-all 必须逐个 join（[`WorkerHandle`] struct 文档）。
    /// worker 侧 panic 原样重抛（fail-visible，禁静默吞 JoinError）。
    ///
    /// 禁在驱动回调内 join 同一 worker（自等死锁）。
    pub fn join(mut self) {
        self.sched.close();
        if let Some(thread) = self.thread.take() {
            if let Err(panic) = thread.join() {
                // worker 侧 panic 原样重抛（fail-visible，禁静默吞 JoinError）。
                std::panic::resume_unwind(panic);
            }
        }
    }
}

impl Drop for WorkerHandle {
    /// drop = 只请求**本 worker** 停机（per-worker 停信标），**不 join、不关闸**
    /// （#72）：关闸是 scheduler-wide 操作（[`Scheduler::close`]），丢一个句柄不得
    /// 停无关 worker、不得取消既有登记。
    ///
    /// Z P4′：信标在 Wake Gate CS 内置位（SeqCst）并 O(1) 摘除 `waiters` 槽位
    /// （若 target 为 backup 则同 CS E3 重选新 backup 并 unpark），Gate 内对
    /// 目标句柄定向 `unpark` ×1——sticky token 封闭「判定后、park 前」窗口；
    /// 无关 worker 不被唤醒（owner 若 Busy 在跑 callback，信标不中断，待其
    /// 返回后进 LP-1 退位继任）。
    ///
    /// 禁 join：句柄可能在 worker 自身回调内被 drop ⇒ 自等死锁。
    ///
    /// worker 正在长回调中时，须等回调返回才检查停信标——Drop 后线程仍在途
    /// （回调未返回前不退出）；确认终止/传播 panic 必须显式
    /// [`WorkerHandle::join`]（G29-D4）。
    ///
    /// 丢弃路径**不确认**线程终止、**不传播** worker panic（仅
    /// [`WorkerHandle::join`] 确认终止并原样重抛 panic）。
    fn drop(&mut self) {
        let _ = &self.stop; // 与 node.stop 同一 Arc 信标，P4′ 统一经 node.stop 落 Gate CS
        stop_worker_node(&self.sched.shared, &self.node);
        // thread（Option<JoinHandle>）随之 drop ⇒ std 语义 = detach（非阻塞）。
    }
}

thread_local! {
    /// 当前线程若是 Z worker 则为其路由 id，外部 producer 线程为 `None`
    /// （§3.2/§7.1 self-exclusion 身份载体；O(1) 读，零 OS tid 查询）。
    static CURRENT_WORKER_ID: std::cell::Cell<Option<WorkerId>> = const { std::cell::Cell::new(None) };
}

fn current_worker_id() -> Option<WorkerId> {
    CURRENT_WORKER_ID.with(std::cell::Cell::get)
}

// 测试面线程本地「当前线程持有 Gate guard 深度」计数（仅 cfg(test)，生产零成本零代码）。
// 供 try_reserve_outside_gate 边界断言与 Gate CS 零分配核验（线程本地 ⇒ 零跨线程误报）。
#[cfg(test)]
thread_local! {
    static IN_GATE_CS_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn in_gate_cs_depth() -> usize {
    IN_GATE_CS_DEPTH.with(|c| c.get())
}

// ── #[cfg(test)] 专属 Gate CS 全局分配/释放计数器（生产构建零残留）──────────────
// 双物理隔离计数面：
// ① 负载面 `GATE_CS_LOAD_ALLOC_BY_TAG` / `GATE_CS_LOAD_DEALLOC_BY_TAG`：只统计同时满足
//    `GATE_ALLOC_PROBE_ARMED`（worker_loop 入口自动布防）且 `tag = GATE_WORKER_PROBE_TAG > 0`
//    的 worker 线程，按测试专属 tag 分槽累加 ⇒ 并行测试/主线程夹具互不污染。
// ② 手验面 `GATE_CS_MANUAL_*`：只统计测试主线程显式经 RAII helper 布防的手动窗口，
//    绝不触碰负载面数组。
// 钩子内纪律：只读 `const { Cell::new(..) }` TLS 且一律 `.try_with(...).unwrap_or(..)`（禁 `.with()` 防
// TLS 惰性初始化递归分配），只调 `fetch_add(Relaxed)` 静态原子，绝不分配、不加锁、不 panic。

#[cfg(test)]
thread_local! {
    static GATE_ALLOC_PROBE_ARMED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static GATE_WORKER_PROBE_TAG: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static GATE_MANUAL_PROBE_ARMED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
const GATE_PROBE_TAG_SLOTS: usize = 128;

#[cfg(test)]
static GATE_CS_LOAD_ALLOC_BY_TAG: [AtomicUsize; GATE_PROBE_TAG_SLOTS] =
    [const { AtomicUsize::new(0) }; GATE_PROBE_TAG_SLOTS];

#[cfg(test)]
static GATE_CS_LOAD_DEALLOC_BY_TAG: [AtomicUsize; GATE_PROBE_TAG_SLOTS] =
    [const { AtomicUsize::new(0) }; GATE_PROBE_TAG_SLOTS];

#[cfg(test)]
static GATE_CS_MANUAL_ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);

#[cfg(test)]
static GATE_CS_MANUAL_DEALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);

#[cfg(test)]
static NEXT_GATE_PROBE_TAG: AtomicU64 = AtomicU64::new(1);

#[cfg(test)]
fn gate_cs_probe_alloc_event() {
    let in_gate = IN_GATE_CS_DEPTH.try_with(|c| c.get()).unwrap_or(0) > 0;
    if !in_gate {
        return;
    }
    if GATE_ALLOC_PROBE_ARMED
        .try_with(|c| c.get())
        .unwrap_or(false)
    {
        let tag = GATE_WORKER_PROBE_TAG.try_with(|c| c.get()).unwrap_or(0);
        if tag > 0 && (tag as usize) < GATE_PROBE_TAG_SLOTS {
            GATE_CS_LOAD_ALLOC_BY_TAG[tag as usize].fetch_add(1, AtomicOrd::Relaxed);
        }
    }
    if GATE_MANUAL_PROBE_ARMED
        .try_with(|c| c.get())
        .unwrap_or(false)
    {
        GATE_CS_MANUAL_ALLOC_COUNT.fetch_add(1, AtomicOrd::Relaxed);
    }
}

#[cfg(test)]
fn gate_cs_probe_dealloc_event() {
    let in_gate = IN_GATE_CS_DEPTH.try_with(|c| c.get()).unwrap_or(0) > 0;
    if !in_gate {
        return;
    }
    if GATE_ALLOC_PROBE_ARMED
        .try_with(|c| c.get())
        .unwrap_or(false)
    {
        let tag = GATE_WORKER_PROBE_TAG.try_with(|c| c.get()).unwrap_or(0);
        if tag > 0 && (tag as usize) < GATE_PROBE_TAG_SLOTS {
            GATE_CS_LOAD_DEALLOC_BY_TAG[tag as usize].fetch_add(1, AtomicOrd::Relaxed);
        }
    }
    if GATE_MANUAL_PROBE_ARMED
        .try_with(|c| c.get())
        .unwrap_or(false)
    {
        GATE_CS_MANUAL_DEALLOC_COUNT.fetch_add(1, AtomicOrd::Relaxed);
    }
}

#[cfg(test)]
struct GateCsAllocProbe;

#[cfg(test)]
unsafe impl std::alloc::GlobalAlloc for GateCsAllocProbe {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        gate_cs_probe_alloc_event();
        // SAFETY: layout 由调用方按 GlobalAlloc 契约给出；严格原样转发 System。
        unsafe { std::alloc::System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: std::alloc::Layout) -> *mut u8 {
        gate_cs_probe_alloc_event();
        // SAFETY: 同上，严格原样转发 System。
        unsafe { std::alloc::System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, new_size: usize) -> *mut u8 {
        // realloc 按 PM 约定归入 alloc 类计数（不另计 dealloc，且显式重写防默认实现走 alloc+dealloc）。
        gate_cs_probe_alloc_event();
        // SAFETY: ptr/layout/new_size 由调用方按 GlobalAlloc 契约给出；原样转发 System.realloc。
        unsafe { std::alloc::System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        gate_cs_probe_dealloc_event();
        // SAFETY: ptr/layout 由调用方按 GlobalAlloc 契约给出；原样转发 System.dealloc。
        unsafe { std::alloc::System.dealloc(ptr, layout) }
    }
}

#[cfg(test)]
#[global_allocator]
static GATE_CS_ALLOCATOR_PROBE: GateCsAllocProbe = GateCsAllocProbe;

#[cfg(test)]
struct ManualGateProbeGuard(bool);

#[cfg(test)]
impl Drop for ManualGateProbeGuard {
    fn drop(&mut self) {
        let prev = self.0;
        GATE_MANUAL_PROBE_ARMED.with(|c| c.set(prev));
    }
}

/// 当前测试线程布防手动 Gate CS 分配自证探针的 RAII helper（返回 f 的结果并恢复原布防值）。
#[cfg(test)]
fn with_gate_alloc_probe_armed_for_current_thread<R>(f: impl FnOnce() -> R) -> R {
    let prev = GATE_MANUAL_PROBE_ARMED.with(|c| {
        let p = c.get();
        c.set(true);
        p
    });
    let _guard = ManualGateProbeGuard(prev);
    f()
}

#[cfg(not(test))]
type GateGuard<'a> = MutexGuard<'a, GateState>;

#[cfg(test)]
struct GateGuard<'a> {
    inner: MutexGuard<'a, GateState>,
}

#[cfg(test)]
impl std::ops::Deref for GateGuard<'_> {
    type Target = GateState;
    fn deref(&self) -> &GateState {
        &self.inner
    }
}

#[cfg(test)]
impl std::ops::DerefMut for GateGuard<'_> {
    fn deref_mut(&mut self) -> &mut GateState {
        &mut self.inner
    }
}

#[cfg(test)]
impl Drop for GateGuard<'_> {
    fn drop(&mut self) {
        IN_GATE_CS_DEPTH.with(|c| c.set(c.get().saturating_sub(1)));
    }
}

/// Wake Gate 锁：中毒恢复 `into_inner`（禁 `.unwrap()`，§7.7.1）。
fn lock_gate(gate: &Mutex<GateState>) -> GateGuard<'_> {
    let g = gate.lock().unwrap_or_else(PoisonError::into_inner);
    #[cfg(test)]
    {
        IN_GATE_CS_DEPTH.with(|c| c.set(c.get().saturating_add(1)));
        GateGuard { inner: g }
    }
    #[cfg(not(test))]
    {
        g
    }
}

fn slot_of(node: &WorkerNode) -> Option<usize> {
    let i = node.wait_slot.load(AtomicOrd::Relaxed);
    if i == SLOT_NONE { None } else { Some(i) }
}

fn is_backup_node(g: &GateState, id: WorkerId) -> bool {
    g.backup.as_ref().is_some_and(|b| b.id == id)
}

fn owner_busy(g: &GateState) -> bool {
    g.timer_owner.is_some() && !g.owner_armed
}

fn unpark_node(node: &WorkerNode) {
    #[cfg(test)]
    node.unpark_count.fetch_add(1, AtomicOrd::Relaxed);
    // 不 clone Arc：直接借引用调用；句柄未发布或线程已终止均安全（§7.7.1）。
    if let Some(h) = node.handle.get() {
        h.unpark();
    }
}

/// swap_remove(i) + 被移动末位节点 `wait_slot` 同步改写（INV-SLOT 同 CS 原子）。
/// 调用方须保证 `i < g.waiters.len()`。
fn remove_waiter_at(g: &mut GateState, i: usize) {
    let removed = g.waiters.swap_remove(i);
    removed.wait_slot.store(SLOT_NONE, AtomicOrd::Relaxed);
    if let Some(moved) = g.waiters.get(i) {
        moved.wait_slot.store(i, AtomicOrd::Relaxed);
    }
}

/// 摘除 `node` 的表槽（先验 slot 下标与 id，不符再纯读线性扫定位）：零分配、
/// 不 panic，返回是否确实移除了表项。被摘出的 `Arc<WorkerNode>` 立即释放
/// （纯 std 析构，无用户回调代码）。
fn remove_waiter_node_safe(g: &mut GateState, node: &WorkerNode) -> bool {
    let pos = match slot_of(node) {
        Some(i) if g.waiters.get(i).is_some_and(|w| w.id == node.id) => Some(i),
        _ => g.waiters.iter().position(|w| w.id == node.id),
    };
    node.wait_slot.store(SLOT_NONE, AtomicOrd::Relaxed);
    if let Some(i) = pos {
        remove_waiter_at(g, i);
        true
    } else {
        false
    }
}

/// `WorkerId` 耗尽时 `try_spawn_worker` 返回的稳定静态消息（`ErrorKind::Other`）。
const WORKER_ID_EXHAUSTED_MSG: &str = "scheduler internal worker id space exhausted";

/// 在创建 `WorkerNode`、闭包与 OS 线程之前预留 `WorkerId`（不持锁；`Relaxed` RMW 保证唯一预留）。
/// 合法发放域为 `1..=u32::MAX - 1`；`u32::MAX` 保留为耗尽哨兵永不发放，`0` 为未用初始位。
/// 预留成功后即使后续 OS spawn 失败也保持消耗（有意空洞、绝不回滚复用）。
fn allocate_worker_id_checked(next_worker_id: &AtomicU32) -> std::io::Result<u32> {
    next_worker_id
        .fetch_update(AtomicOrd::Relaxed, AtomicOrd::Relaxed, |cur| {
            if cur < u32::MAX { Some(cur + 1) } else { None }
        })
        .map_err(|_| std::io::Error::other(WORKER_ID_EXHAUSTED_MSG))
}

/// 协议纪元空间耗尽（`u64::MAX` 后再递增）的全局 fail-stop：立即终止进程、不 unwind、不 poison 锁。
/// 覆盖宿主 `register`/`tick`/`cancel`、`Drop`、worker L1/L2/L3 全部上下文（`abort` 不可被捕获）。
/// 持 Gate 锁调用时进程立即终止、由 OS 回收全部锁与内存，无存活线程观察半更新状态。
#[cold]
fn generation_fail_stop() -> ! {
    std::process::abort();
}

/// 四站点 Gate 纪元递增唯一入口：调用方持 Gate mutex（由 `&mut GateState` 参数在编译期证明）。
/// `checked_add(1)` 严格单调递增，禁 wrap/saturate；正常写回发生在定向 unpark 之前，顺序不变。
fn advance_generation_or_abort(g: &mut GateState) {
    match g.generation.checked_add(1) {
        Some(next) => g.generation = next,
        None => generation_fail_stop(),
    }
}

/// P1′ 四站点同构通知（§3.2）：Gate CS 内 `generation++` 严格先于双路定向
/// unpark；self-exclusion 仅跳过 `id == self_worker_id` 的那一路 unpark，
/// **绝不豁免 `generation++`**（M-R53-1/5）。外部 producer 的 `self_id` 为
/// `None`（恒不匹配任何 worker id）；worker 侧经 `CURRENT_WORKER_ID` 自动识别。
fn notify_four_sites(shared: &Shared) {
    let self_id = current_worker_id();
    let mut g = lock_gate(&shared.gate);
    advance_generation_or_abort(&mut g);
    if let Some(owner) = &g.timer_owner {
        if Some(owner.id) != self_id {
            unpark_node(owner);
        }
    }
    if let Some(b) = &g.backup {
        if Some(b.id) != self_id {
            unpark_node(b);
        }
    }
}

/// P4′ 定向 stop：Gate CS 内置信标 + O(1) 摘槽 + E3 重选（若 target 是 backup）
/// + 定向 unpark ×1；不取 State 锁、不中断在途 callback、不影响无关 worker。
fn stop_worker_node(shared: &Shared, node: &WorkerNode) {
    {
        let mut g = lock_gate(&shared.gate);
        node.stop.store(true, AtomicOrd::SeqCst);
        remove_waiter_node_safe(&mut g, node);
        if node.role() != Role::Exited {
            node.role.store(Role::Exiting as u8, AtomicOrd::Relaxed);
        }
        shared.reconcile_backup(&mut g);
        unpark_node(node);
    }
}

impl Shared {
    /// E3/D1/D4 名册收敛（Gate CS 内调用）：非 owner_busy（owner 已臂或空缺）
    /// ⇒ `backup = None`（D1 懒降级不 unpark）；owner Busy ⇒ 保留仍在表的有效
    /// backup，否则从 `waiters` 末位提升新 backup 并 unpark（承接 unpark 不豁免）。
    fn reconcile_backup(&self, g: &mut GateState) {
        if !owner_busy(g) {
            g.backup = None;
            return;
        }
        let valid = g.backup.as_ref().is_some_and(|b| {
            slot_of(b).is_some_and(|i| g.waiters.get(i).is_some_and(|w| Arc::ptr_eq(w, b)))
        });
        if valid {
            return;
        }
        g.backup = None;
        if let Some(last) = g.waiters.last() {
            let next = Arc::clone(last);
            g.backup = Some(Arc::clone(&next));
            #[cfg(test)]
            self.z_test.backup_reelect_dock.park();
            unpark_node(&next);
        }
    }

    #[cfg(test)]
    fn gate_owner_id(&self) -> Option<WorkerId> {
        lock_gate(&self.gate).timer_owner.as_ref().map(|o| o.id)
    }

    #[cfg(test)]
    fn gate_backup_id(&self) -> Option<WorkerId> {
        lock_gate(&self.gate).backup.as_ref().map(|b| b.id)
    }

    #[cfg(test)]
    fn backup_armed_count(&self) -> usize {
        usize::from(lock_gate(&self.gate).backup.is_some())
    }

    #[cfg(test)]
    fn gate_waiter_len(&self) -> usize {
        lock_gate(&self.gate).waiters.len()
    }

    /// §8.6 只读名册快照：`(owner_id, backup_id, waiter_ids, slots_ok, owner_armed)`。
    #[cfg(test)]
    fn gate_snapshot_for_test(
        &self,
    ) -> (
        Option<WorkerId>,
        Option<WorkerId>,
        Vec<WorkerId>,
        bool,
        bool,
    ) {
        let g = lock_gate(&self.gate);
        let slots_ok = g
            .waiters
            .iter()
            .enumerate()
            .all(|(i, w)| slot_of(w) == Some(i));
        (
            g.timer_owner.as_ref().map(|o| o.id),
            g.backup.as_ref().map(|b| b.id),
            g.waiters.iter().map(|w| w.id).collect(),
            slots_ok,
            g.owner_armed,
        )
    }

    #[cfg(test)]
    fn check_gate_invariants(&self) -> bool {
        let g = lock_gate(&self.gate);
        let slot_ok = g.waiters.iter().enumerate().all(|(i, w)| {
            slot_of(w) == Some(i) && g.waiters.iter().filter(|x| x.id == w.id).count() == 1
        });
        let inv_backup = match &g.backup {
            Some(b) => {
                let in_table =
                    slot_of(b).is_some_and(|i| g.waiters.get(i).is_some_and(|w| Arc::ptr_eq(w, b)));
                in_table && owner_busy(&g)
            }
            None => true,
        };
        // owner 不在 waiters 表内（槽位角色互斥：owner 槽与表槽不双身份）。
        let owner_out_of_table = g
            .timer_owner
            .as_ref()
            .is_none_or(|o| slot_of(o).is_none() && !g.waiters.iter().any(|w| w.id == o.id));
        // P1-1 名册探针：在表 waiter 不得处于 Running 回调态（领取必先摘槽）。
        let no_running_in_table = g.waiters.iter().all(|w| w.role() != Role::Running);
        slot_ok && inv_backup && owner_out_of_table && no_running_in_table
    }
}

/// P6′ L3-safe 内部 E3（无测试停靠、无分配）：纯字段写 + 非 self 承接 unpark。
fn p6_e3_safe(g: &mut GateState) {
    if !owner_busy(g) {
        g.backup = None;
        return;
    }
    let valid = g.backup.as_ref().is_some_and(|b| {
        slot_of(b).is_some_and(|i| g.waiters.get(i).is_some_and(|w| Arc::ptr_eq(w, b)))
    });
    if valid {
        return;
    }
    g.backup = None;
    if let Some(last) = g.waiters.last() {
        let next = Arc::clone(last);
        g.backup = Some(Arc::clone(&next));
        unpark_node(&next);
    }
}

/// `p6_prime_l3_safe`（§7.7.1 骨架）：**单 Gate 锁 + `into_inner`、不取 State
/// 锁、零堆分配、零 unwrap/assert**、自清槽位/backup + owner 退位继任/E3 +
/// 非 panic 自洽验证（返回 `true` = 交接且自洽通过）。
fn p6_prime_l3_safe(gate: &Mutex<GateState>, node: &WorkerNode) -> bool {
    let mut g = lock_gate(gate);
    // 1) 先完成 self 槽位自清 ⇒ 下方继任 pop 池内不可能含 self。
    remove_waiter_node_safe(&mut g, node);
    // 2) self 为 backup ⇒ 清 backup + E3-safe。
    if is_backup_node(&g, node.id) {
        g.backup = None;
        p6_e3_safe(&mut g);
    }
    // 3) self 为 owner ⇒ 退位 pop 继任（D2 若 pop 到 backup 身份移交）或置空。
    if g.timer_owner.as_ref().is_some_and(|o| o.id == node.id) {
        if let Some(v) = g.waiters.pop() {
            v.wait_slot.store(SLOT_NONE, AtomicOrd::Relaxed);
            if is_backup_node(&g, v.id) {
                g.backup = None; // D2
            }
            g.timer_owner = Some(Arc::clone(&v));
            g.owner_armed = false;
            v.pending_role
                .store(Role::TimerOwner as u8, AtomicOrd::Relaxed);
            v.role.store(Role::TimerOwner as u8, AtomicOrd::Relaxed);
            unpark_node(&v); // 继任承接 unpark，不受 self-exclusion 豁免
            p6_e3_safe(&mut g);
        } else {
            g.timer_owner = None;
            g.owner_armed = false;
            g.backup = None;
        }
    } else {
        p6_e3_safe(&mut g);
    }
    node.role.store(Role::Exited as u8, AtomicOrd::Relaxed);
    node.wait_slot.store(SLOT_NONE, AtomicOrd::Relaxed);
    // 4) 非 panic 验证（禁 assert!/debug_assert!；纯切片迭代与字段读）。
    let slots_ok = g
        .waiters
        .iter()
        .enumerate()
        .all(|(idx, w)| slot_of(w) == Some(idx));
    let inv_backup_ok = match &g.backup {
        Some(b) => owner_busy(&g) && slot_of(b).is_some(),
        None => true,
    };
    let ok = g.timer_owner.as_ref().is_none_or(|o| o.id != node.id)
        && g.backup.as_ref().is_none_or(|b| b.id != node.id)
        && g.waiters.iter().all(|w| w.id != node.id)
        && slots_ok
        && inv_backup_ok;
    drop(g);
    ok
}

/// 共用安全 P6′ 包装（§7.7.5）：内层 `catch_unwind` 兜住 handler 二次 panic，
/// 与自洽验证 `false` 一并走显式 `std::process::abort()` fail-stop。
fn run_p6_prime_safe(shared: &Shared, node: &WorkerNode) {
    let r = catch_unwind(AssertUnwindSafe(|| p6_prime_l3_safe(&shared.gate, node)));
    if !matches!(r, Ok(true)) {
        std::process::abort();
    }
    #[cfg(test)]
    shared
        .z_test
        .p6_exit_handoff_total
        .fetch_add(1, AtomicOrd::Relaxed);
}

/// H5 / owner ⑧ / plain ⑧ 共用 park 薄包装（§8.4）：生产恒真走 `park_timeout(d)`
/// 或 `park()`（空堆 `None` 无限 park）；测试一次性 `ForceSpurious` 短路返回且不
/// 调 OS park、不 unpark、不消费 sticky token（首分量标记该注入分支）。
/// 返回 `(injected_spurious, os_timed_out)`：std `thread::park_timeout` 返回 `()`
/// （无 `ParkTimeoutResult` 类型），测试簿记以真实 OS 单调耗时 `elapsed >= d`
/// 观测是否睡满超时（不依赖臂值是否为 0 猜源）。**协议决策绝不读取第二个分量**：
/// 生产非测试分支恒返回 `(false, false)` 且调用方忽略。
fn gate_park(shared: &Shared, park_dur: Option<Duration>) -> (bool, bool) {
    #[cfg(test)]
    if shared.z_test.park_fault.swap(0, AtomicOrd::SeqCst) == 1 {
        return (true, false);
    }
    #[cfg(not(test))]
    let _ = shared;
    match park_dur {
        None => {
            thread::park();
            (false, false)
        }
        Some(d) => {
            #[cfg(test)]
            let t0 = std::time::Instant::now();
            thread::park_timeout(d);
            #[cfg(test)]
            let out = (false, t0.elapsed() >= d);
            #[cfg(not(test))]
            let out = (false, false);
            out
        }
    }
}

fn park_tracked(shared: &Shared, node: &WorkerNode, dur: Option<Duration>) {
    #[cfg(test)]
    node.park_state.store(true, AtomicOrd::Relaxed);
    #[cfg(not(test))]
    let _ = node;
    let _ = gate_park(shared, dur);
    #[cfg(test)]
    node.park_state.store(false, AtomicOrd::Relaxed);
}

/// H5 包装（§4.1/§4.2/§8.1）：进入 `pending`，醒后第一语句归 `discharged`
/// （不分返回源），并做测试面三源互斥账与 τ0/τ0_sp 停靠。
fn h5_park(shared: &Shared, node: &WorkerNode, timeout: Option<Duration>) -> ArmPhase {
    #[cfg(not(test))]
    let _ = ArmPhase::Pending; // 生产栈相位标记：H5 进入即 pending（§4.1）
    #[cfg(test)]
    {
        shared
            .z_test
            .backup_phase
            .store(ArmPhase::Pending as u8, AtomicOrd::Relaxed);
        shared.z_test.last_h5_entry_h2_seq.store(
            shared.z_test.h2_state_read_seq.load(AtomicOrd::Relaxed),
            AtomicOrd::Relaxed,
        );
        node.park_state.store(true, AtomicOrd::Relaxed);
        let cur_h2 = shared.z_test.h2_state_read_seq.load(AtomicOrd::Relaxed);
        let prev_h2 = shared.z_test.prev_h5_entry_h2_seq.load(AtomicOrd::Relaxed);
        if prev_h2 != u64::MAX && prev_h2 == cur_h2 {
            shared
                .z_test
                .h5_without_h2_reentry
                .fetch_add(1, AtomicOrd::Relaxed);
        }
        shared
            .z_test
            .prev_h5_entry_h2_seq
            .store(cur_h2, AtomicOrd::Relaxed);
        let inflight_now = shared.z_test.h5_inflight.fetch_add(1, AtomicOrd::Relaxed) + 1;
        shared
            .z_test
            .max_h5_inflight
            .fetch_max(inflight_now, AtomicOrd::Relaxed);
        shared.z_test.last_h5_timeout_ms.store(
            timeout.map_or(u64::MAX, |d| d.as_millis() as u64),
            AtomicOrd::Relaxed,
        );
        shared.z_test.e5_dock.park(); // e5 边：fresh 重臂已提交、进 H5 前（二段布防用）
    }
    #[cfg(not(test))]
    let _ = node;
    let (injected_sp, timed_out_os) = gate_park(shared, timeout);
    // 醒后第一语句：本轮观察义务已兑付 ⇒ discharged（协议决策不读返回源/计时结果）。
    let phase = ArmPhase::Discharged;
    #[cfg(not(test))]
    let _ = (injected_sp, timed_out_os);
    #[cfg(test)]
    {
        shared.z_test.h5_inflight.fetch_sub(1, AtomicOrd::Relaxed);
        node.park_state.store(false, AtomicOrd::Relaxed);
        shared
            .z_test
            .backup_phase
            .store(phase as u8, AtomicOrd::Relaxed);
        shared
            .z_test
            .h5_return_total
            .fetch_add(1, AtomicOrd::Relaxed);
        if injected_sp {
            shared.z_test.last_h2_seq_at_spurious_return.store(
                shared.z_test.h2_state_read_seq.load(AtomicOrd::Relaxed),
                AtomicOrd::Relaxed,
            );
            shared.z_test.tok_ret_at_sp_return.store(
                shared.z_test.tok_ret_cnt.load(AtomicOrd::Relaxed),
                AtomicOrd::Relaxed,
            );
            shared.z_test.sp_ret_cnt.fetch_add(1, AtomicOrd::Relaxed);
        } else if timed_out_os {
            shared
                .z_test
                .timeout_ret_cnt
                .fetch_add(1, AtomicOrd::Relaxed);
        } else {
            shared.z_test.tok_ret_cnt.fetch_add(1, AtomicOrd::Relaxed);
        }
        // τ0 与 τ0_sp 共用「discharged 后、LP-1 前」物理停靠位置（§8.2）。
        if injected_sp {
            shared.z_test.tau0_sp_dock.park();
        } else {
            shared.z_test.tau0_dock.park();
        }
    }
    phase
}

/// LP-4 backup 臂 H1–H5（`initial_g0 = Some` 为 E1 初选快径：选举 CS 已兼作
/// H1，§4.2）。H3 复核失败弃 `d_b` 直接返回 LP-1；H5 醒后必回 LP-1 重检。
fn run_backup_h1_to_h5(sched: &Scheduler, node: &WorkerNode, initial_g0: Option<u64>) {
    let shared = &sched.shared;
    #[cfg(not(test))]
    let _ = ArmPhase::None; // 进入本轮臂时 phase 初值为 none（§4.1）
    #[cfg(test)]
    {
        shared
            .z_test
            .backup_phase
            .store(ArmPhase::None as u8, AtomicOrd::Relaxed);
        shared.z_test.e0_dock.park(); // e0 边：进入本轮 H1 之前（初相位 none）
    }
    let g0 = match initial_g0 {
        Some(g0) => g0,
        None => {
            // H1：Gate 单锁确认身份与读 generation=g0，H1 尾即释放。
            let g = lock_gate(&shared.gate);
            if g.closed_g || node.stop.load(AtomicOrd::SeqCst) || !is_backup_node(&g, node.id) {
                drop(g);
                return;
            }
            let g0 = g.generation;
            drop(g);
            #[cfg(test)]
            shared.z_test.h1_dock.park(); // e1 边（H1 Gate 释放后）
            g0
        }
    };
    // H2：State 单锁读 d_b（跳墓碑；next_pending_deadline 自带锁外析构墓碑），
    // 全程与 Gate 无嵌套，H2 尾即释放。
    let d_b = sched.next_pending_deadline();
    #[cfg(test)]
    {
        shared
            .z_test
            .h2_state_read_seq
            .fetch_add(1, AtomicOrd::Relaxed);
        shared.z_test.h2_dock.park(); // e2 边（H2 后、H3 前）
    }
    // H3：Gate 单锁复核 ¬closed_g ∧ ¬stop ∧ backup==self ∧ generation==g0。
    let committed = {
        let g = lock_gate(&shared.gate);
        let ok = !g.closed_g
            && !node.stop.load(AtomicOrd::SeqCst)
            && is_backup_node(&g, node.id)
            && g.generation == g0;
        #[cfg(test)]
        if ok {
            // 提交臂的代数快照 g0（M-ZC-a「臂代数 ≥ 事件代数」簿记判据载体）。
            shared.z_test.backup_arm_gen.store(g0, AtomicOrd::Relaxed);
        }
        ok
    };
    #[cfg(test)]
    {
        shared.z_test.backup_phase.store(
            if committed {
                ArmPhase::Committed as u8
            } else {
                ArmPhase::None as u8
            },
            AtomicOrd::Relaxed,
        );
        shared.z_test.h3_dock.park(); // H3 Gate 释放后（含复核失败点停靠）
    }
    if !committed {
        // 弃 d_b（禁携带复用）→ 回循环顶分派重入。
        return;
    }
    // H4（步骤 4.5 白名单：H3 unlock 至 H5 park 之间仅 {phase 栈写, Clock 采样,
    // saturating_sub}：零锁、零阻塞、零 token 消费点，Clock 双锁外取样 M-R53-4）。
    let phase = ArmPhase::Committed;
    #[cfg(not(test))]
    let _ = phase;
    let now_s = shared.clock.now_instant();
    let timeout = d_b.map(|d| d.saturating_duration_since(now_s));
    #[cfg(test)]
    {
        debug_assert_eq!(phase, ArmPhase::Committed);
        shared.z_test.fault_check(2, 0, "L3_FAULT_CLOCK");
        shared.z_test.h4_dock.park(); // e4 边（H4 后、H5 前）
    }
    let after = h5_park(shared, node, timeout);
    debug_assert_eq!(after, ArmPhase::Discharged);
    // 无条件回 LP-1（外层下一轮循环顶分派），绝不复用 d_b。
}

enum StepFlow {
    Continue,
    ExitNormal,
    ExitL2Panic,
}

const MIN_WAITER_CAPACITY: usize = 4;

#[cfg(test)]
fn in_gate_cs_for_reserve_check() -> bool {
    in_gate_cs_depth() != 0
}

/// 唯一 `try_reserve_exact` 调用点：函数级断言证明执行时**不持有 Gate guard**
/// （测试面线程本地 `IN_GATE_CS_DEPTH` 判据 ⇒ 零跨线程误报；非测试构建零检查零代码）。
fn try_reserve_outside_gate(
    candidate: &mut Vec<Arc<WorkerNode>>,
    target: usize,
) -> Result<(), std::collections::TryReserveError> {
    #[cfg(test)]
    assert!(
        !in_gate_cs_for_reserve_check(),
        "Gate CS 内禁止 reserve/分配 backing（§1.2 白名单）"
    );
    candidate.try_reserve_exact(target)
}

/// 容量准备失败出口：调用点保证 Gate/State guard 均已释放 ⇒ 静态字面量 panic（零格式化、
/// 零动态分配）→ 由外层 L3 `catch_unwind` → `p6_prime_l3_safe` → `resume_unwind` 原 payload。
fn panic_waiter_reserve_failed() -> ! {
    panic!("scheduler waiter backing try_reserve_exact failed (CapacityOverflow/AllocError)")
}

fn drop_vec_after_gate_release(_shared: &Arc<Shared>, v: Vec<Arc<WorkerNode>>) {
    #[cfg(test)]
    {
        // Drop 探针：线程本地 Gate CS 深度（`lock_gate`/`GateGuard::drop` 精确配对）判定当前线程
        // 是否持有任何 Gate guard——不受他线程并发占锁影响（`try_lock` WouldBlock 会被他线程干扰误报）。
        // 若变异把本释放移到 Gate CS 内（drop(g) 之前），深度 ≥1 ⇒ fail +1 且 ok 不增 ⇒ 测试红。
        if in_gate_cs_depth() == 0 {
            _shared
                .z_test
                .cap_drop_probe_ok
                .fetch_add(1, AtomicOrd::Relaxed);
        } else {
            _shared
                .z_test
                .cap_drop_probe_fail
                .fetch_add(1, AtomicOrd::Relaxed);
        }
    }
    drop(v);
}

/// 阶段 B（Gate/State 全不持锁入口）：为 LP-3 plain worker 准备 `waiters` spare capacity。
///
/// 严格照审计给定阶段 B 控制流：锁外读快照 → 锁外建空 candidate + `try_reserve_exact` →
/// 重取 Gate 重读槽位/长度/容量 → 不需安装（已有槽或他人已扩出 spare）则放 Gate 后再 drop
/// candidate 并返回；仍满且 candidate 不足则放 Gate → 锁外 drop candidate → 循环重试（禁锁内
/// 扩容补救）；容量足够则把既有元素按原序 append（Arc 指针转移，零 clone 零分配）进 candidate
/// 后 `swap` 换入新 backing（元素下标不变 ⇒ INV-SLOT `wait_slot` 天然保持），**先 `drop(g)` 释放 Gate、
/// 再锁外 drop 换出的旧 backing** 返回。
/// 返回条件保证「已有槽 / closed / stop / `len < capacity`」之一成立 ⇒ 回阶段 A 不会满容量空转。
fn prepare_waiter_spare(shared: &Arc<Shared>, node: &WorkerNode) {
    loop {
        // 1) 锁内短读快照（无分配），块结束即释放 Gate guard。
        let (snap_len, snap_cap) = {
            let g = lock_gate(&shared.gate);
            if slot_of(node).is_some()
                || g.closed_g
                || node.stop.load(AtomicOrd::SeqCst)
                || g.waiters.len() < g.waiters.capacity()
            {
                return;
            }
            (g.waiters.len(), g.waiters.capacity())
        };

        // 2) 完全不持 Gate/State：创建空 candidate 并 try_reserve_exact（checked/saturating 几何 target）。
        let required = match snap_len.checked_add(1) {
            Some(r) => r,
            None => panic_waiter_reserve_failed(), // 纯算术溢出前未建 candidate，Gate/State 均无锁
        };
        let base_target = required
            .max(snap_cap.saturating_mul(2))
            .max(MIN_WAITER_CAPACITY);
        #[cfg(not(test))]
        let target = base_target;
        #[cfg(test)]
        let target = {
            let mut t = base_target;
            let ov = shared
                .z_test
                .cap_target_override
                .swap(0, AtomicOrd::Relaxed);
            if ov != 0 {
                t = ov;
            }
            if shared
                .z_test
                .reserve_overflow_inject
                .swap(false, AtomicOrd::Relaxed)
            {
                // 真实触发 try_reserve_exact 的 CapacityOverflow（容量*元素大小溢出 isize::MAX），
                // 零真实内存分配压力。
                t = usize::MAX;
            }
            t
        };
        let mut candidate: Vec<Arc<WorkerNode>> = Vec::new();
        if try_reserve_outside_gate(&mut candidate, target).is_err() {
            drop(candidate); // Gate/State 双锁外释放（失败时 candidate 仍为空/无有效元素）
            panic_waiter_reserve_failed(); // Gate 外静态字面量 panic → L3
        }

        #[cfg(test)]
        {
            // try_reserve_exact 契约后置断言：Ok 时 capacity ≥ target。生产构建零残留；
            // 测试面可把「谎报 Ok 却未分配容量」类变异在锁外立即判红（而非退化成无界 retry 超时）。
            assert!(
                candidate.capacity() >= target,
                "try_reserve_exact 返回 Ok 后 candidate.capacity() 必须 ≥ target"
            );
            shared
                .z_test
                .cap_prepared_outside
                .fetch_add(1, AtomicOrd::Relaxed);
            shared
                .z_test
                .last_candidate_cap
                .store(candidate.capacity(), AtomicOrd::Relaxed);
            // 阶段 B 测试停靠缝：candidate 已备妥、重取 Gate 之前（此处无锁，可安全等待）。
            // cap_prep_once 一次性模式避免拦截其它并发 worker 的阶段 B。
            if shared.z_test.cap_prep_once.swap(false, AtomicOrd::Relaxed) {
                shared.z_test.cap_prep_dock.arm();
                shared.z_test.cap_prep_dock.park();
            }
        }

        // 3) 重取 Gate 重验证（绝不沿用阶段 A 或快照的旧观察）+ 安装/延后 drop。
        {
            let mut g = lock_gate(&shared.gate);
            if slot_of(node).is_some()
                || g.closed_g
                || node.stop.load(AtomicOrd::SeqCst)
                || g.waiters.len() < g.waiters.capacity()
            {
                #[cfg(test)]
                shared
                    .z_test
                    .cap_spare_skips
                    .fetch_add(1, AtomicOrd::Relaxed);
                drop(g); // 先释放 Gate guard
                drop_vec_after_gate_release(shared, candidate); // 未采用 candidate 在锁外 drop
                return; // 回 LP-1 走当前最新角色分支（不重用过期 StateStep）
            }
            let needed = match g.waiters.len().checked_add(1) {
                Some(n) => n,
                None => {
                    drop(g);
                    panic_waiter_reserve_failed();
                }
            };
            if candidate.capacity() < needed {
                #[cfg(test)]
                shared
                    .z_test
                    .cap_retry_insufficient
                    .fetch_add(1, AtomicOrd::Relaxed);
                drop(g); // 先释放 Gate guard
                drop_vec_after_gate_release(shared, candidate); // candidate 在锁外 drop 后才重试
                continue;
            }
            // 候选容量足够 ⇒ 既有元素按原序 move 进 candidate（Arc 指针转移，非 clone、零分配；
            // candidate.capacity() ≥ old_len 已由 needed 校验保证），再 swap backing。
            // 旧元素下标逐个不变 ⇒ INV-SLOT 既有 wait_slot 天然保持；candidate 换回旧 backing（已空）。
            let old_len = g.waiters.len();
            candidate.append(&mut g.waiters);
            debug_assert_eq!(candidate.len(), old_len);
            #[cfg(test)]
            shared
                .z_test
                .last_installed_candidate_cap
                .store(candidate.capacity(), AtomicOrd::Relaxed);
            std::mem::swap(&mut g.waiters, &mut candidate);
            debug_assert_eq!(g.waiters.len(), old_len);
            debug_assert!(candidate.is_empty());
            debug_assert!(
                g.waiters.len() < g.waiters.capacity(),
                "安装后 spare capacity 已证"
            );
            #[cfg(test)]
            shared.z_test.cap_installs.fetch_add(1, AtomicOrd::Relaxed);
            drop(g); // 先释放 Gate guard ⇒ 旧 backing Vec 释放绝不发生在 Gate 内
            drop_vec_after_gate_release(shared, candidate); // candidate 现为换出的旧空 backing
            return;
        }
    }
}

enum LoopAction {
    Exit,
    /// LP-3 阶段 A 预检：node 未入表且 `waiters.len() == capacity` ⇒ 退出持锁块走阶段 B。
    PrepareCapacity,
    Run {
        entry: Entry,
        handed_off: bool,
    },
    /// 在 Gate⊃State 内 pop 出单枚墓碑条目，所有权移出到锁外（Gate/State 均释放后）
    /// 才 `drop`——零分配且用户捕获物析构绝不发生在 Gate CS 内。
    PruneOne(Entry),
    OwnerPark(Option<Instant>),
    PlainPark,
    BackupArm(Option<u64>),
}

enum StateStep {
    Tombstone(Entry),
    Claim(Entry),
    Idle(Option<Instant>),
}

/// Gate⊃S 内的无分配读取原语（PM-F1）：**禁 Vec/禁分配/禁在锁内 drop Entry**。
/// 单步 pop 至多一个条目（墓碑或到期 PENDING 活条目）并以 `StateStep` 移出所有权，
/// 或直接给出非墓碑堆顶的 `Idle(d)`。
fn step_state_locked(s: &mut HeapState, now: Instant) -> StateStep {
    match s.heap.peek() {
        Some(Reverse(e)) if e.task.state.load(AtomicOrd::SeqCst) != PENDING => match s.heap.pop() {
            Some(Reverse(e)) => StateStep::Tombstone(e),
            None => StateStep::Idle(None),
        },
        Some(Reverse(e)) if e.deadline <= now => match s.heap.pop() {
            Some(Reverse(e)) => StateStep::Claim(e),
            None => StateStep::Idle(None),
        },
        Some(Reverse(e)) => StateStep::Idle(Some(e.deadline)),
        None => StateStep::Idle(None),
    }
}

/// 一轮 LP-1 循环体（整体位于 L3 `catch_unwind` 闭包内；所有锁 guard 均为本
/// 函数局部变量，panic unwind 时先于此函数返回而释放 ⇒ L3 handler 入口 0 锁）。
fn run_one_loop_step(sched: &Arc<Scheduler>, node: &Arc<WorkerNode>) -> StepFlow {
    let shared = &sched.shared;
    shared.worker_passes.fetch_add(1, AtomicOrd::SeqCst);
    if node.stop.load(AtomicOrd::SeqCst) || sched.is_closed() {
        return StepFlow::ExitNormal;
    }
    // pre-tick 框架步：reclaim_cancelled（含锁外析构用户捕获物）与堆顶墓碑剪除
    // （State 单锁、锁外析构、零临时 Vec）在 L3 覆盖内、进 Gate 前完成（PM-F1）。
    sched.reclaim_cancelled();
    sched.prune_top_tombstones();
    #[cfg(test)]
    shared.z_test.pre_lp1_dock.park(); // pre-LP-1 无锁窗（PM-F1 守卫与竞态构造用）
    #[cfg(test)]
    shared.z_test.fault_check(1, 0, "L3_FAULT_RECLAIM"); // State 锁已释放后的锁外注入点

    #[cfg(test)]
    shared.z_test.fault_check(2, 0, "L3_FAULT_CLOCK");
    'lp1: loop {
        // LP-1 判定样本在 State/Gate 锁外取样（issue#101 / C-12：Clock 禁入锁内）。
        // 每次阶段 B 后重入均重取新鲜 now（不携带过期 StateStep/时间样本）。
        let now = shared.clock.now_instant();

        let action = {
            // ① Gate CS（LP-1）：closed/stop 最优先 → owner → backup → 在表/plain。
            let mut g = lock_gate(&shared.gate);
            #[cfg(test)]
            shared.z_test.fault_check(4, 1, "L3_FAULT_GATE"); // Gate CS 持锁注入（测 Gate poison）

            if g.closed_g || node.stop.load(AtomicOrd::SeqCst) {
                LoopAction::Exit
            } else {
                // P2′③ timer_owner 空缺 ⇒ 当前 idle worker 自任 owner（若自身尚在
                // waiters 表先摘槽，保持 owner 不同时在表内）。
                if g.timer_owner.is_none() {
                    remove_waiter_node_safe(&mut g, node);
                    g.timer_owner = Some(Arc::clone(node));
                    g.owner_armed = false;
                    node.pending_role
                        .store(Role::TimerOwner as u8, AtomicOrd::Relaxed);
                    node.role.store(Role::TimerOwner as u8, AtomicOrd::Relaxed);
                }
                let is_owner = g.timer_owner.as_ref().is_some_and(|o| o.id == node.id);
                let is_backup = is_backup_node(&g, node.id);

                if is_owner {
                    // LP-2 owner 路径（P2′④ + P3′ 先交接再执行 + ⑥′ 定稿）。
                    let step = {
                        let mut s = lock(&shared.state); // Gate ⊃ State：仅无分配 peek/pop
                        step_state_locked(&mut s, now)
                    };
                    if let StateStep::Tombstone(t) = step {
                        // 窗口内新落的墓碑：不在表内变动身份、不按墓碑锚入睡，直接锁外析构后重查。
                        LoopAction::PruneOne(t)
                    } else if let StateStep::Claim(entry) = step {
                        // ④ 有 ready work：绝不带工作入睡。交接规则（先交接再执行）：
                        // waiters 非空 ⇒ pop 末位移交 owner（D2 若 pop 到 backup）后
                        // 本 worker 以普通身份跑回调；表空 ⇒ E2 owner 转 Busy 自跑。
                        let mut handed_off = false;
                        if let Some(v) = g.waiters.pop() {
                            v.wait_slot.store(SLOT_NONE, AtomicOrd::Relaxed);
                            if is_backup_node(&g, v.id) {
                                g.backup = None; // D2：backup 接管为 owner-transitioning
                            }
                            g.timer_owner = Some(Arc::clone(&v));
                            g.owner_armed = false;
                            v.pending_role
                                .store(Role::TimerOwner as u8, AtomicOrd::Relaxed);
                            v.role.store(Role::TimerOwner as u8, AtomicOrd::Relaxed);
                            unpark_node(&v);
                            shared.reconcile_backup(&mut g);
                            handed_off = true;
                        } else {
                            // E2：owner 转 Busy（表空 ⇒ 无 backup 义务）。
                            g.owner_armed = false;
                            g.backup = None;
                        }
                        node.pending_role
                            .store(Role::WorkWaiter as u8, AtomicOrd::Relaxed);
                        node.role.store(Role::Running as u8, AtomicOrd::Relaxed);
                        LoopAction::Run { entry, handed_off }
                    } else if let StateStep::Idle(d) = step {
                        // ⑥′ owner 臂定稿（D1）：owner_armed=true 同 CS 清 backup（懒降级不 unpark）。
                        g.owner_armed = true;
                        g.backup = None;
                        node.role.store(Role::TimerOwner as u8, AtomicOrd::Relaxed);
                        LoopAction::OwnerPark(d)
                    } else {
                        LoopAction::PlainPark // 不可达（上方 Tombstone 已截获）
                    }
                } else if is_backup {
                    // LP-4 backup 醒后/进入路径（P2b④）：④ State 重检 ready ⇒
                    // backup=None + 自清表槽 + E3 重选 + claim，以普通 worker 身份执行；
                    // 非 ready ⇒ H1–H5 重臂。
                    let step = {
                        let mut s = lock(&shared.state); // Gate ⊃ State：仅无分配 peek/pop
                        step_state_locked(&mut s, now)
                    };
                    if let StateStep::Tombstone(t) = step {
                        LoopAction::PruneOne(t)
                    } else if let StateStep::Claim(entry) = step {
                        remove_waiter_node_safe(&mut g, node);
                        g.backup = None;
                        shared.reconcile_backup(&mut g);
                        node.pending_role
                            .store(Role::WorkWaiter as u8, AtomicOrd::Relaxed);
                        node.role.store(Role::Running as u8, AtomicOrd::Relaxed);
                        LoopAction::Run {
                            entry,
                            handed_off: false,
                        }
                    } else {
                        LoopAction::BackupArm(None)
                    }
                } else if slot_of(node).is_none() && g.waiters.len() == g.waiters.capacity() {
                    // 阶段 A 容量预检（Gate 内、不取 State 锁）：node 未入表且满 ⇒
                    // 不读 State、不生成 StateStep，直接退出持锁块做阶段 B。
                    LoopAction::PrepareCapacity
                } else {
                    // LP-3 plain / 在表重决路径：④ 重检后 ready 则领取（不 publish），
                    // 否则 ⑥″ publish 入表并按 E1 决定是否当选 backup。
                    let step = {
                        let mut s = lock(&shared.state); // Gate ⊃ State（INV-PUBLISH 前置 ④；无分配）
                        step_state_locked(&mut s, now)
                    };
                    if let StateStep::Tombstone(t) = step {
                        LoopAction::PruneOne(t)
                    } else if let StateStep::Claim(entry) = step {
                        // P1-1：在表 plain worker 经 LP-3 领取后也必须摘表槽——否则回调
                        // 在途期间会被 E3/reconcile 从 waiters 误选为 backup（Running 占槽）。
                        remove_waiter_node_safe(&mut g, node);
                        node.pending_role
                            .store(Role::WorkWaiter as u8, AtomicOrd::Relaxed);
                        node.role.store(Role::Running as u8, AtomicOrd::Relaxed);
                        LoopAction::Run {
                            entry,
                            handed_off: false,
                        }
                    } else {
                        if slot_of(node).is_none() {
                            // 每次 push 前在同 Gate CS 证明 spare capacity；proof 与 push 间不放 Gate。
                            debug_assert!(g.waiters.len() < g.waiters.capacity());
                            node.wait_slot.store(g.waiters.len(), AtomicOrd::Relaxed);
                            g.waiters.push(Arc::clone(node));
                        }
                        node.pending_role
                            .store(Role::WorkWaiter as u8, AtomicOrd::Relaxed);
                        node.role.store(Role::WorkWaiter as u8, AtomicOrd::Relaxed);
                        if !g.owner_armed && g.backup.is_none() {
                            // E1：publish 与选举同 Gate CS（INV-PUBLISH 已由上方 ④ 检查）。
                            g.backup = Some(Arc::clone(node));
                            #[cfg(test)]
                            shared.z_test.backup_elect_dock.park();
                            // 初选快径：本选举 CS 兼作 H1（直接带 g0 进 H2–H5）。
                            LoopAction::BackupArm(Some(g.generation))
                        } else {
                            // plain waiter：无观察臂，纯 park() 等 handoff/stop/close 唤醒。
                            LoopAction::PlainPark
                        }
                    }
                }
            }
        };

        return match action {
            LoopAction::PrepareCapacity => {
                // `action` 块已结束 ⇒ `g`（Gate guard）已 drop、无 State guard、无 StateStep 存活。
                // 阶段 B 在完全无锁区间做 try_reserve_exact + 重验证 + 安装/重试后回阶段 A 重入 LP-1。
                prepare_waiter_spare(shared, node);
                continue 'lp1;
            }
            LoopAction::Exit => return StepFlow::ExitNormal,
            LoopAction::PruneOne(entry) => {
                // 断言锚：此处 Gate 与 State 锁均已释放（action 块已结束）⇒ 用户捕获物
                // Drop 不在 Gate CS 内运行；堆分配在上方 Gate CS 内全程零发生。
                drop(entry);
                StepFlow::Continue
            }
            LoopAction::Run { entry, handed_off } => {
                #[cfg(not(test))]
                let _ = handed_off;
                #[cfg(test)]
                if handed_off {
                    shared.z_test.transfer_dock.park();
                }
                // L2：只包 fire 点火驱动段（含 fire 内重臂 Clock 采样/框架 bug）；
                // 用户 callback panic 已由 L1 摘除。L2 命中后消费 panic（不 rethrow）
                // ⇒ 外层 L3 永远收不到 L2 panic（层间零重叠，§7.7.2）。
                let r = catch_unwind(AssertUnwindSafe(|| {
                    sched.fire(entry, now);
                }));
                if r.is_err() {
                    StepFlow::ExitL2Panic
                } else {
                    StepFlow::Continue
                }
            }
            LoopAction::OwnerPark(d) => {
                // ⑦ 已释放 Gate（action 块结束即 drop(g)）→ ⑧ owner_arm_hook 与 park；
                // Clock 双锁外取样 M-R52-4，醒后回 LP-1 重采样。
                #[cfg(test)]
                shared.z_test.owner_arm_hook.park();
                let now_s = shared.clock.now_instant();
                let timeout = d.map(|d| d.saturating_duration_since(now_s));
                park_tracked(shared, node, timeout);
                StepFlow::Continue
            }
            LoopAction::PlainPark => {
                park_tracked(shared, node, None);
                StepFlow::Continue
            }
            LoopAction::BackupArm(h1_g0) => {
                run_backup_h1_to_h5(sched, node, h1_g0);
                StepFlow::Continue
            }
        };
    }
}

/// 驱动主循环（Z Owner + Backup）：外层 loop 每轮迭代体包 **L3 loop-step
/// `catch_unwind`**（包在锁临界区之外，捕获时局部 guard 已全部 drop ⇒ 本线程 0 锁）；
/// 内层 L2 只包 `fire` 且消费 panic 不 rethrow ⇒ L3 永不收到 L2 panic。
///
/// 三条终止控制流（§7.7.4/7.7.5）全部先经 `p6_prime_l3_safe` 死前交接（带内层
/// catch→abort 保护）：
/// - 正常退出（stop/closed）：P6′ 后 `return`（join 得 `Ok`）；
/// - L2 命中：`panics` +1 → P6′ → `return`（join 得 `Ok`，G29-D6 不变）；
/// - L3 命中（非 fire 框架步 panic）：不增 `panic_count`，P6′ 验证通过后
///   `resume_unwind` **原 payload**（join 原样重抛，§9.3-7 新增 L3 合同）。
///
/// teardown 路径不发同步 `embed_event!`（§9.3 / G29-D7）。
fn worker_loop(sched: Arc<Scheduler>, node: Arc<WorkerNode>) {
    // INV-HANDLE：线程体首指令发布句柄，先于任何入表/owner 任命动作。
    let _ = node.handle.set(Arc::new(thread::current()));
    CURRENT_WORKER_ID.with(|c| c.set(Some(node.id)));
    #[cfg(test)]
    {
        let tag = sched.shared.z_test.gate_probe_tag.load(AtomicOrd::Relaxed);
        GATE_WORKER_PROBE_TAG.with(|c| c.set(tag));
        GATE_ALLOC_PROBE_ARMED.with(|c| c.set(true));
    }
    loop {
        match catch_unwind(AssertUnwindSafe(|| run_one_loop_step(&sched, &node))) {
            Ok(StepFlow::Continue) => continue,
            Ok(StepFlow::ExitNormal) => {
                run_p6_prime_safe(&sched.shared, &node);
                #[cfg(test)]
                sched.shared.z_test.exit_dock.park();
                #[cfg(test)]
                GATE_ALLOC_PROBE_ARMED.with(|c| c.set(false));
                CURRENT_WORKER_ID.with(|c| c.set(None));
                return;
            }
            Ok(StepFlow::ExitL2Panic) => {
                sched.shared.panics.fetch_add(1, AtomicOrd::SeqCst);
                run_p6_prime_safe(&sched.shared, &node);
                #[cfg(test)]
                sched.shared.z_test.exit_dock.park();
                #[cfg(test)]
                GATE_ALLOC_PROBE_ARMED.with(|c| c.set(false));
                CURRENT_WORKER_ID.with(|c| c.set(None));
                return;
            }
            Err(payload) => {
                #[cfg(test)]
                sched
                    .shared
                    .z_test
                    .l3_enter_cnt
                    .fetch_add(1, AtomicOrd::Relaxed);
                run_p6_prime_safe(&sched.shared, &node);
                #[cfg(test)]
                {
                    sched.shared.z_test.exit_dock.park();
                    sched
                        .shared
                        .z_test
                        .handoff_done_before_unwind
                        .store(true, AtomicOrd::Relaxed);
                    GATE_ALLOC_PROBE_ARMED.with(|c| c.set(false));
                }
                std::panic::resume_unwind(payload);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use skeleton::clock::MockClock;

    use super::*;

    // ── 容量 setter 与注册共锁线性化（issue#95）──────────────────────────
    //
    // `set_capacity` 与 `register` 共用 `shared.state`；本区用 `SettleGate`
    // 把注册线程停在「已按旧 cap 裁决、尚未入堆」的状态锁窗口里，确定性构造
    // setter 想插在裁决与提交之间的交错。禁 sleep 竞速。

    /// setter 的反向有界等待上限：正确实现下 setter 必被状态锁挡住 ⇒ 必然超时。
    const SETTER_BLOCK_LIMIT: Duration = Duration::from_millis(300);

    // ── #337 post-merge hardening：C1 generation / C2 WorkerId 耗尽边界与 P2 backing 驻留观测 ──
    // 测试只通过私有字段（本模块子作用域）注入边界值，生产代码无 cfg(test) 字段/分支/方法。

    fn set_gate_gen_for_test(sched: &Scheduler, v: u64) {
        lock_gate(&sched.shared.gate).generation = v;
    }

    fn gate_gen_for_test(sched: &Scheduler) -> u64 {
        lock_gate(&sched.shared.gate).generation
    }

    fn hardening_wait_until(what: &str, mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready() {
            assert!(Instant::now() < deadline, "有界等待超时: {what}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// 子进程环境守卫：父测试设 1 时才执行剧本，普通 `cargo test` 全量跑时本入口秒退。
    const GEN_CHILD_ENV: &str = "SCHED_TEST_GEN_ABORT_CHILD";
    const GEN_CHILD_MODE_ENV: &str = "SCHED_TEST_GEN_ABORT_MODE";
    const GEN_CHILD_CTX_ENV: &str = "SCHED_TEST_GEN_ABORT_CTX";

    /// 六个上下文覆盖全部四个真实通知站点 + Drop 析构 + L1 catch_unwind 内取消：
    /// `register`(站点1) / `cancel`(站点2显式) / `drop_handle`(站点2 Drop) /
    /// `reclaim`(站点3) / `every_rearm`(站点4) / `callback_cancel_l1`(站点2 在 L1 catch 内)。
    const GEN_ABORT_CTXS: [&str; 6] = [
        "register",
        "cancel",
        "drop_handle",
        "reclaim",
        "every_rearm",
        "callback_cancel_l1",
    ];

    fn run_gen_child_script(mode: &str, ctx: &str) {
        assert!(mode == "normal" || mode == "abort");
        let normal = mode == "normal";
        let start_gen = if normal { u64::MAX - 1 } else { u64::MAX };

        match ctx {
            "register" => {
                let sched = Scheduler::new(Arc::new(MockClock::new()));
                let h = sched
                    .try_after(Duration::from_secs(60), || {})
                    .expect("site1 register");
                h.detach(); // 防 Drop 在 MAX 时再次触发站点 2
                set_gate_gen_for_test(&sched, start_gen);
                let h2 = sched
                    .try_after(Duration::from_secs(60), || {})
                    .expect("site1 register under test");
                h2.detach();
                if normal {
                    assert_eq!(
                        gate_gen_for_test(&sched),
                        u64::MAX,
                        "站点 1 正常边界恰增到 MAX"
                    );
                    assert_eq!(sched.live_registrations(), 2);
                }
            }
            "cancel" => {
                let sched = Scheduler::new(Arc::new(MockClock::new()));
                let h = sched
                    .try_after(Duration::from_secs(60), || {})
                    .expect("register for cancel");
                set_gate_gen_for_test(&sched, start_gen);
                let won = h.cancel();
                h.detach();
                if normal {
                    assert!(won, "取消必须赢");
                    assert_eq!(
                        gate_gen_for_test(&sched),
                        u64::MAX,
                        "站点 2 显式取消恰增到 MAX"
                    );
                    assert_eq!(sched.live_registrations(), 0);
                }
            }
            "drop_handle" => {
                let sched = Scheduler::new(Arc::new(MockClock::new()));
                let h = sched
                    .try_after(Duration::from_secs(60), || {})
                    .expect("register for drop");
                set_gate_gen_for_test(&sched, start_gen);
                drop(h); // Drop -> cancel_inner(false) -> 站点 2
                if normal {
                    assert_eq!(gate_gen_for_test(&sched), u64::MAX, "Drop 取消恰增到 MAX");
                    assert_eq!(sched.live_registrations(), 0);
                }
            }
            "reclaim" => {
                let sched = Scheduler::new(Arc::new(MockClock::new()));
                let mut hs = Vec::with_capacity(TOMBSTONE_FLOOR);
                for _ in 0..TOMBSTONE_FLOOR {
                    hs.push(
                        sched
                            .try_after(Duration::from_secs(60), || {})
                            .expect("tombstone seed"),
                    );
                }
                for h in hs {
                    assert!(h.cancel(), "预造墓碑取消必赢");
                }
                // 此时 cancel_epoch - scanned_epoch = 16、resident = 16、total = 16 全达阈值。
                set_gate_gen_for_test(&sched, start_gen);
                let fired = sched.tick(); // 顶部 reclaim_cancelled -> 重建 -> 站点 3
                if normal {
                    assert_eq!(fired, 0);
                    assert_eq!(
                        sched.heap_len(),
                        0,
                        "16 条墓碑必须确实被重建摘除（排除早退假过）"
                    );
                    assert_eq!(
                        gate_gen_for_test(&sched),
                        u64::MAX,
                        "站点 3 reclaim 恰增到 MAX"
                    );
                }
            }
            "every_rearm" => {
                let clock = Arc::new(MockClock::new());
                let sched = Scheduler::new(clock.clone());
                let fires = Arc::new(AtomicUsize::new(0));
                let fires2 = Arc::clone(&fires);
                let h = sched
                    .every(Duration::from_millis(10), move || {
                        fires2.fetch_add(1, AtomicOrd::SeqCst);
                    })
                    .expect("every register");
                h.detach(); // 保留堆内周期任务，解除句柄 Drop 取消
                clock.advance(Duration::from_millis(10));
                set_gate_gen_for_test(&sched, start_gen);
                let fired = sched.tick(); // Every 回调后重臂 push -> 站点 4
                if normal {
                    assert_eq!(fired, 1, "周期任务到期点火一次");
                    assert_eq!(fires.load(AtomicOrd::SeqCst), 1, "回调真实执行（正向计数）");
                    assert_eq!(sched.live_registrations(), 1, "重臂后周期任务仍活跃入堆");
                    assert_eq!(gate_gen_for_test(&sched), u64::MAX, "站点 4 重臂恰增到 MAX");
                }
            }
            "callback_cancel_l1" => {
                let sched = Scheduler::new(Arc::new(MockClock::new()));
                let inner = sched
                    .try_after(Duration::from_secs(60), || {})
                    .expect("inner handle");
                let won_cell = Arc::new(AtomicBool::new(false));
                let won_cb = Arc::clone(&won_cell);
                let outer = sched
                    .after(Duration::ZERO, move || {
                        won_cb.store(inner.cancel(), AtomicOrd::SeqCst);
                    })
                    .expect("outer callback task");
                outer.detach();
                set_gate_gen_for_test(&sched, start_gen);
                let fired = sched.tick(); // 回调在 L1 catch_unwind 内调 cancel -> 站点 2
                if normal {
                    assert_eq!(fired, 1);
                    assert!(
                        won_cell.load(AtomicOrd::SeqCst),
                        "回调内取消真实获胜（正向事件）"
                    );
                    assert_eq!(sched.panic_count(), 0, "正常路径无 panic 被 L1 捕获");
                    assert_eq!(
                        gate_gen_for_test(&sched),
                        u64::MAX,
                        "L1 内站点 2 恰增到 MAX"
                    );
                }
            }
            other => panic!("unknown gen child ctx: {other}"),
        }
    }

    /// 子进程入口（不直接触发当前 runner 的 abort）。
    #[test]
    fn z_gen_abort_child_entry() {
        if std::env::var_os(GEN_CHILD_ENV).is_none() {
            return;
        }
        let mode = std::env::var(GEN_CHILD_MODE_ENV).expect("child mode env");
        let ctx = std::env::var(GEN_CHILD_CTX_ENV).expect("child ctx env");
        run_gen_child_script(&mode, &ctx);
        if mode == "abort" {
            // abort 模式若未 fail-stop 而走到这里：显式 exit(0) 让父进程必判红。
            std::process::exit(0);
        }
        // normal 模式：正常返回交 libtest 打印 "1 passed" 并以 0 退出（供父进程核验正向运行）。
    }

    fn spawn_gen_child(mode: &str, ctx: &str) -> std::process::Output {
        let exe = std::env::current_exe().expect("current test executable");
        // libtest 用例全名不含 crate 名（module_path!() 含 `std_ext::`，剥掉前缀）。
        let path = module_path!()
            .strip_prefix("std_ext::")
            .unwrap_or(module_path!());
        let full_name = format!("{path}::z_gen_abort_child_entry");
        std::process::Command::new(exe)
            .args(["--exact", "--nocapture"])
            .arg(&full_name)
            .env(GEN_CHILD_ENV, "1")
            .env(GEN_CHILD_MODE_ENV, mode)
            .env(GEN_CHILD_CTX_ENV, ctx)
            .output()
            .expect("spawn gen child test process")
    }

    fn assert_child_aborted_not_panicked(out: &std::process::Output, ctx: &str) {
        assert!(
            !out.status.success(),
            "ctx={ctx}: 耗尽时必须异常终止，不得继续通知后正常返回；stderr={}",
            String::from_utf8_lossy(&out.stderr)
        );
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            // 精确要求 SIGABRT(6)：若变异成持锁 panic! 则 signal() 为 None（退出码 101）→ 红。
            assert_eq!(
                out.status.signal(),
                Some(6),
                "ctx={ctx}: 必须由 abort() 产生 SIGABRT 而非 panic/unwind 退出"
            );
        }
        #[cfg(windows)]
        {
            // 101 为 Rust panic 标准退出码；排除 0 与 101 即证明非 unwind/panic 路径（MSVC abort 常为 0xC0000409）。
            match out.status.code() {
                Some(c) => assert!(
                    c != 0 && c != 101,
                    "ctx={ctx}: 非成功但退出码疑似 Rust panic(101): {c}"
                ),
                None => panic!("ctx={ctx}: 无退出码且非正常退出，无法确认 abort 终止"),
            }
        }
    }

    /// C1 正常边界：`MAX-2 -> MAX-1 -> MAX` 正常推进不误杀（debug/release 语义一致）。
    #[test]
    fn z_gen_1_boundary_normal_increment() {
        let sched = Scheduler::new(Arc::new(MockClock::new()));
        set_gate_gen_for_test(&sched, u64::MAX - 2);
        let a = sched
            .try_after(Duration::from_secs(1), || {})
            .expect("first");
        a.detach();
        assert_eq!(gate_gen_for_test(&sched), u64::MAX - 1);
        let b = sched
            .try_after(Duration::from_secs(1), || {})
            .expect("second");
        b.detach();
        assert_eq!(
            gate_gen_for_test(&sched),
            u64::MAX,
            "最后一个合法值 MAX 必须正常递增成功"
        );
    }

    /// C1 耗尽边界矩阵：六个真实上下文各跑 normal（MAX-1 正向断言）与 abort（MAX 必须 SIGABRT/非 101）。
    /// normal 子进程断言 stdout 含 `1 passed`，排除 `--exact` 过滤零命中导致的假绿。
    #[test]
    fn z_gen_2_real_abort_subprocess() {
        for ctx in GEN_ABORT_CTXS {
            let norm = spawn_gen_child("normal", ctx);
            assert!(
                norm.status.success(),
                "ctx={ctx}: normal 控制剧本（MAX-1）必须成功跑通目标站点: stderr={}",
                String::from_utf8_lossy(&norm.stderr)
            );
            assert!(
                String::from_utf8_lossy(&norm.stdout).contains("1 passed"),
                "ctx={ctx}: 子进程必须恰好执行 1 个测试而非过滤器零命中: stdout={}",
                String::from_utf8_lossy(&norm.stdout)
            );
            let out = spawn_gen_child("abort", ctx);
            assert_child_aborted_not_panicked(&out, ctx);
        }
    }

    // WorkerId 测试专用静态缝：每个静态只被对应一个测试函数使用（测试并行互不串扰）。
    static WID1_SPAWN_CALLS: AtomicUsize = AtomicUsize::new(0);
    static WID2_SPAWN_CALLS: AtomicUsize = AtomicUsize::new(0);
    static WID2_FAIL_SPAWN: AtomicBool = AtomicBool::new(false);

    fn wid1_spawn_stub(
        name: &str,
        body: Box<dyn FnOnce() + Send>,
    ) -> std::io::Result<JoinHandle<()>> {
        WID1_SPAWN_CALLS.fetch_add(1, AtomicOrd::SeqCst);
        thread::Builder::new().name(name.to_owned()).spawn(body)
    }

    fn wid2_spawn_stub(
        name: &str,
        body: Box<dyn FnOnce() + Send>,
    ) -> std::io::Result<JoinHandle<()>> {
        WID2_SPAWN_CALLS.fetch_add(1, AtomicOrd::SeqCst);
        if WID2_FAIL_SPAWN.load(AtomicOrd::SeqCst) {
            return Err(io::Error::from(io::ErrorKind::WouldBlock));
        }
        thread::Builder::new().name(name.to_owned()).spawn(body)
    }

    /// C2 边界与耗尽：`MAX-1` 发放一次成功、此后恒 `Err(Other)`；耗尽失败零 OS spawn 调用、
    /// 零 Gate/closed 状态变化；`spawn_worker` 带因 panic 含固定消息；调度器保持开放继续点火。
    #[test]
    fn z_wid_1_u32_exhaustion_never_wraps_or_reuses_and_scheduler_stays_open() {
        WID1_SPAWN_CALLS.store(0, AtomicOrd::SeqCst);
        let clock = Arc::new(skeleton::clock::SystemClock);
        let sched = Arc::new(Scheduler::with_spawn(clock, wid1_spawn_stub as SpawnFn));

        let h0 = sched.try_spawn_worker().expect("initial worker spawn");
        assert_eq!(h0.node.id, 1, "首个 WorkerId 从 1 起");
        assert_eq!(WID1_SPAWN_CALLS.load(AtomicOrd::SeqCst), 1);

        sched
            .shared
            .next_worker_id
            .store(u32::MAX - 1, AtomicOrd::Relaxed);
        let h1 = sched.try_spawn_worker().expect("MAX-1 must be allocated");
        assert_eq!(h1.node.id, u32::MAX - 1);
        assert_ne!(h1.node.id, u32::MAX, "u32::MAX 哨兵永不发放给任何 worker");
        assert_eq!(
            sched.shared.next_worker_id.load(AtomicOrd::Relaxed),
            u32::MAX,
            "计数器推进到耗尽哨兵 MAX"
        );

        // h1 线程还在异步入表：先 drop h1（P4′ 停机），经 Weak<WorkerNode> 等 h1 节点与槽位彻底释放，
        // 再等 Gate 快照连续两次一致（名册静止）后抓基线，避免把 h0/h1 正常入表误算成失败副作用。
        let weak_h1 = Arc::downgrade(&h1.node);
        drop(h1);
        hardening_wait_until("h1 节点及全部 Gate 引用释放", || {
            weak_h1.strong_count() == 0
        });
        let gate_before = loop {
            let s1 = sched.shared.gate_snapshot_for_test();
            thread::sleep(Duration::from_millis(5));
            let s2 = sched.shared.gate_snapshot_for_test();
            if s1 == s2 {
                break s1;
            }
        };
        let calls_after_ok = WID1_SPAWN_CALLS.load(AtomicOrd::SeqCst);
        let closed_g_before = lock_gate(&sched.shared.gate).closed_g;
        let strong_before = Arc::strong_count(&sched);

        for attempt in 0..3 {
            let err = sched.try_spawn_worker().err().unwrap_or_else(|| {
                panic!("耗尽后第 {attempt} 次调用必须返回 Err，不得回绕/饱和复用")
            });
            assert_eq!(err.kind(), io::ErrorKind::Other);
            assert_eq!(err.to_string(), WORKER_ID_EXHAUSTED_MSG);
            assert_eq!(
                sched.shared.next_worker_id.load(AtomicOrd::Relaxed),
                u32::MAX,
                "耗尽后计数器不得回绕或漂移"
            );
            assert_eq!(
                WID1_SPAWN_CALLS.load(AtomicOrd::SeqCst),
                calls_after_ok,
                "耗尽失败不得触碰 OS spawn（若把检查放到 spawn 之后本条即红）"
            );
            assert_eq!(
                sched.shared.gate_snapshot_for_test(),
                gate_before,
                "Gate 名册零副作用"
            );
            assert_eq!(
                lock_gate(&sched.shared.gate).closed_g,
                closed_g_before,
                "Gate closed 位不变"
            );
            assert_eq!(
                Arc::strong_count(&sched),
                strong_before,
                "无泄漏 Arc<Scheduler> 引用"
            );
        }

        // 兼容 panic 入口：带因 panic，消息含固定耗尽文本与 Other kind，且仍不调用 OS spawn。
        let panic_res = std::panic::catch_unwind(AssertUnwindSafe(|| sched.spawn_worker()));
        let payload = match panic_res {
            Ok(_) => panic!("spawn_worker 在耗尽时必须带因 panic"),
            Err(payload) => payload,
        };
        let msg = payload
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| payload.downcast_ref::<&'static str>().copied())
            .unwrap_or("");
        assert!(
            msg.contains(WORKER_ID_EXHAUSTED_MSG),
            "panic 消息须可区分耗尽: {msg}"
        );
        assert!(
            msg.contains("Other"),
            "panic 消息须含 ErrorKind::Other: {msg}"
        );
        assert_eq!(WID1_SPAWN_CALLS.load(AtomicOrd::SeqCst), calls_after_ok);
        assert_eq!(sched.shared.gate_snapshot_for_test(), gate_before);

        // 调度器仍开放、既有 worker 照常点火任务（真实 SystemClock + worker，符合 G29-D11）。
        assert!(!sched.is_closed(), "耗尽不得关闸");
        let hits = Arc::new(AtomicUsize::new(0));
        let hits2 = Arc::clone(&hits);
        sched
            .after(Duration::from_millis(1), move || {
                hits2.fetch_add(1, AtomicOrd::SeqCst);
            })
            .expect("耗尽后注册照常受理")
            .detach();
        hardening_wait_until("既有 worker 点火到期任务", || {
            hits.load(AtomicOrd::SeqCst) == 1
        });
        assert!(!sched.is_closed());
        assert!(sched.shared.check_gate_invariants(), "Gate 名册不变量");

        // 清理：先确认 open 语义断言已完成再 close（WorkerHandle::join 也会 close，这里用 drop + strong_count 等退出）。
        sched.close();
        drop(h0);
        hardening_wait_until("全部 worker 线程退出释放 Scheduler", || {
            Arc::strong_count(&sched.shared) == 1
        });
    }

    /// C2 OS spawn 失败：消耗 ID 且不回滚（留下有意空洞）；错误 `kind` 原样保留与耗尽 `Other` 可区分；
    /// close 后未耗尽遵循 G29-D5、耗尽优先返回 Other 且不建线程。
    #[test]
    fn z_wid_2_os_spawn_failure_consumes_id_and_no_rollback() {
        WID2_SPAWN_CALLS.store(0, AtomicOrd::SeqCst);
        WID2_FAIL_SPAWN.store(true, AtomicOrd::SeqCst);
        let clock = Arc::new(skeleton::clock::SystemClock);
        let sched = Arc::new(Scheduler::with_spawn(clock, wid2_spawn_stub as SpawnFn));

        let e1 = sched
            .try_spawn_worker()
            .err()
            .expect("injected OS spawn failure must Err");
        assert_eq!(
            e1.kind(),
            io::ErrorKind::WouldBlock,
            "OS 错误 kind 原样不改写"
        );
        assert_ne!(
            e1.to_string(),
            WORKER_ID_EXHAUSTED_MSG,
            "OS 失败不与 ID 耗尽混淆"
        );
        assert_eq!(
            WID2_SPAWN_CALLS.load(AtomicOrd::SeqCst),
            1,
            "确实调用了 OS spawn"
        );
        assert_eq!(
            sched.shared.next_worker_id.load(AtomicOrd::Relaxed),
            2,
            "OS spawn 失败消耗已预留 ID 1，不回滚计数器"
        );
        assert_eq!(sched.shared.gate_waiter_len(), 0, "失败不残留 Gate 槽位");

        WID2_FAIL_SPAWN.store(false, AtomicOrd::SeqCst);
        let h = sched.try_spawn_worker().expect("next spawn succeeds");
        assert_eq!(h.node.id, 2, "下一个成功 ID 为 2（空洞 1 永不复用）");
        assert!(h.node.id != 1);

        // close 后：ID 未耗尽遵循 G29-D5（仍建线程返回 Ok）；ID 耗尽则 Err(Other) 且不再建线程。
        sched.close();
        assert!(sched.is_closed());
        let h_after_close = sched
            .try_spawn_worker()
            .expect("G29-D5 close 后未耗尽仍 Ok");
        assert_eq!(h_after_close.node.id, 3);
        drop(h_after_close);
        let calls_before_exhausted = WID2_SPAWN_CALLS.load(AtomicOrd::SeqCst);
        sched
            .shared
            .next_worker_id
            .store(u32::MAX, AtomicOrd::Relaxed);
        let e_closed = sched
            .try_spawn_worker()
            .err()
            .expect("close 后耗尽仍返回 Err");
        assert_eq!(e_closed.kind(), io::ErrorKind::Other);
        assert_eq!(e_closed.to_string(), WORKER_ID_EXHAUSTED_MSG);
        assert_eq!(
            WID2_SPAWN_CALLS.load(AtomicOrd::SeqCst),
            calls_before_exhausted
        );
        assert!(sched.is_closed(), "close 状态不被失败路径改动");

        drop(h);
        hardening_wait_until("close 后全部 worker 退出", || {
            Arc::strong_count(&sched.shared) == 1
        });
    }

    /// C2 并发临界竞争：`next = MAX-1` 放 N 线程同时抢，恰 1 个拿到最后合法 ID，其余全部 `Other`。
    #[test]
    fn z_wid_3_concurrent_exhaustion_at_most_one_winner() {
        let sched = Arc::new(Scheduler::new(Arc::new(skeleton::clock::SystemClock)));
        sched
            .shared
            .next_worker_id
            .store(u32::MAX - 1, AtomicOrd::Relaxed);
        const N: usize = 8;
        let barrier = Arc::new(std::sync::Barrier::new(N));
        let (tx, rx) = std::sync::mpsc::channel();
        let mut joiners = Vec::with_capacity(N);
        for _ in 0..N {
            let s = Arc::clone(&sched);
            let b = Arc::clone(&barrier);
            let txc = tx.clone();
            joiners.push(thread::spawn(move || {
                b.wait();
                let r = s.try_spawn_worker();
                let _ = txc.send(r);
            }));
        }
        drop(tx);
        for j in joiners {
            j.join().expect("contender thread must not panic");
        }
        let mut ok_count = 0usize;
        let mut err_count = 0usize;
        let mut keep_handle = None;
        while let Ok(r) = rx.recv_timeout(Duration::from_secs(5)) {
            match r {
                Ok(h) => {
                    ok_count += 1;
                    assert_eq!(h.node.id, u32::MAX - 1, "唯一成功者拿到最后合法 ID");
                    assert_ne!(h.node.id, u32::MAX);
                    keep_handle = Some(h);
                }
                Err(e) => {
                    err_count += 1;
                    assert_eq!(e.kind(), io::ErrorKind::Other);
                    assert_eq!(e.to_string(), WORKER_ID_EXHAUSTED_MSG);
                }
            }
        }
        assert_eq!((ok_count, err_count), (1, N - 1), "恰 1 胜其余耗尽");
        assert_eq!(
            sched.shared.next_worker_id.load(AtomicOrd::Relaxed),
            u32::MAX
        );
        assert!(sched.shared.gate_waiter_len() <= 1);
        assert!(sched.shared.check_gate_invariants(), "Gate 名册不变量");
        sched.close();
        drop(keep_handle);
        hardening_wait_until("并发测试 worker 全部退出", || {
            Arc::strong_count(&sched.shared) == 1
        });
    }

    /// P2 waiter backing 高水位驻留与 drop 释放观测：峰值并发 worker → 全部 stop → idle →
    /// `waiters.len()==0` 而 `capacity` 保留（既有合同，非泄漏）→ 释放最后一个 `Arc<Scheduler>` 后
    /// `Weak<Shared>` 必失效（`GateState` 连同 backing Vec 完整析构，不依赖 allocator RSS 是否归还 OS）。
    #[test]
    fn z_waiters_backing_peak_retained_until_scheduler_drop() {
        const PEAK: usize = 32;
        let sched = Arc::new(Scheduler::new(Arc::new(skeleton::clock::SystemClock)));
        let mut handles = Vec::with_capacity(PEAK);
        for _ in 0..PEAK {
            handles.push(sched.try_spawn_worker().expect("spawn peak worker"));
        }
        // 等空闲 worker 稳定入 `waiters`（1 个 timer_owner 外其余为 waiter；>= PEAK-2 即足够）。
        hardening_wait_until("峰值 worker 进入 waiters", || {
            sched.shared.gate_waiter_len() >= PEAK - 2
        });
        let (peak_len, peak_cap) = {
            let g = lock_gate(&sched.shared.gate);
            (g.waiters.len(), g.waiters.capacity())
        };
        assert!(peak_cap >= peak_len && peak_len >= PEAK - 2);

        // 全部 stop（WorkerHandle Drop 在 Gate CS 内 O(1) 摘槽，不关闭调度器）。
        for h in handles {
            drop(h);
        }
        assert_eq!(sched.shared.gate_waiter_len(), 0, "stop 摘槽后 len 归零");
        thread::sleep(Duration::from_millis(200)); // 短时 idle 驻留观察（零锁持有）
        let (idle_len, idle_cap) = {
            let g = lock_gate(&sched.shared.gate);
            assert!(!g.closed_g, "句柄 Drop 不关调度器");
            (g.waiters.len(), g.waiters.capacity())
        };
        assert_eq!(idle_len, 0);
        assert!(
            idle_cap >= peak_cap,
            "backing capacity 只增不减保留至 drop（合同：不在 Gate CS 内 shrink）"
        );
        let elem_bytes = std::mem::size_of::<Arc<WorkerNode>>();
        let retained_backing_est_bytes = idle_cap * elem_bytes;
        let weak_shared = Arc::downgrade(&sched.shared);
        hardening_wait_until("全部 worker 线程退出闭包", || {
            weak_shared.strong_count() == 1
        });
        drop(sched);
        assert!(
            weak_shared.upgrade().is_none(),
            "Scheduler drop 后 Shared/GateState/waiters backing 必须完整释放（非驻留泄漏）"
        );
        eprintln!(
            "scheduler backing manifest | peak_waiters_len={peak_len} | idle_waiters_len={idle_len} | \
             waiters_capacity={idle_cap} | arc_worker_node_size_bytes={elem_bytes} | \
             worker_peak_spawned={PEAK} | retained_backing_est_bytes={retained_backing_est_bytes} \
             (Vec backing 估算，非 allocator RSS) | post_drop_shared_released=true"
        );
    }
    /// issue#95：注册已按旧 cap 裁决（仍持状态锁）时 setter **不可能返回**；
    /// 其后所有注册按新 cap 判定，旧 cap 接纳的注册不被回溯驱逐。
    ///
    /// 变异判别：若 setter 退回「锁外原子 store」，它会在注册停靠期间立即返回
    /// ⇒ 本条红（本测试即该改动的变异锚）。
    #[test]
    fn set_capacity_cannot_linearize_inside_register() {
        let sched = Scheduler::new(Arc::new(MockClock::new()));
        sched.shared.register_gate.arm();

        let registering = {
            let sched = sched.clone();
            thread::spawn(move || sched.try_after(Duration::from_secs(60), || {}))
        };
        assert!(
            sched
                .shared
                .register_gate
                .wait_entered(Duration::from_secs(10)),
            "注册必须停靠在「已读 cap、尚未入堆」的状态锁窗口里"
        );

        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let setting = {
            let sched = sched.clone();
            thread::spawn(move || {
                sched.set_capacity(1);
                let _ = done_tx.send(());
            })
        };
        // 负向断言（OS 时钟有界等待）：setter 不得在注册尚未提交时返回。
        let setter_returned_early = done_rx.recv_timeout(SETTER_BLOCK_LIMIT).is_ok();
        // 先放行再断言：断言失败时也不得把停靠线程留在锁里（否则是挂死而非失败）。
        sched.shared.register_gate.release();
        let handle = registering
            .join()
            .expect("注册线程不得 panic")
            .expect("停靠中的注册按旧 cap（0 = 无界）成功");
        setting.join().expect("setter 线程不得 panic");
        assert!(
            !setter_returned_early,
            "setter 在注册已按旧 cap 裁决、尚未入堆时返回 ⇒ 容量发布未与注册共锁（issue#95）"
        );

        assert_eq!(
            sched.live_registrations(),
            1,
            "旧 cap 接纳的注册必须保留（缩容不回溯驱逐）"
        );
        assert_eq!(
            sched.try_after(Duration::from_secs(60), || {}).err(),
            Some(AdmissionError::Full),
            "setter 之后的新注册按新 cap=1 拒绝"
        );
        assert_eq!(sched.live_registrations(), 1, "拒绝不占额度");
        assert_eq!(sched.rejected_registrations(), 1, "拒绝必须留痕");

        handle.detach();
        sched.close();
    }

    /// issue#95：缩容只挡后续注册；扩容与 `0`（无界）对后续注册立即生效。
    #[test]
    fn set_capacity_shrink_and_expand_apply_to_later_registrations() {
        let sched = Scheduler::new(Arc::new(MockClock::new()));
        sched.set_capacity(1);
        let first = sched
            .try_after(Duration::from_secs(60), || {})
            .expect("空位按 cap=1 接纳");
        assert_eq!(
            sched.try_after(Duration::from_secs(60), || {}).err(),
            Some(AdmissionError::Full),
            "活跃数达 cap=1 ⇒ 后续注册拒绝"
        );

        sched.set_capacity(2);
        let second = sched
            .try_after(Duration::from_secs(60), || {})
            .expect("扩容立即生效");
        sched.set_capacity(1);
        assert_eq!(
            sched.live_registrations(),
            2,
            "缩容到活跃数以下不驱逐既有注册"
        );
        assert_eq!(
            sched.try_after(Duration::from_secs(60), || {}).err(),
            Some(AdmissionError::Full),
            "缩容后新注册按新 cap=1 拒绝"
        );

        sched.set_capacity(0);
        let third = sched
            .try_after(Duration::from_secs(60), || {})
            .expect("0 = 无界：立即生效");
        assert_eq!(sched.live_registrations(), 3);
        assert_eq!(sched.rejected_registrations(), 2, "两次触顶各计一次");

        first.detach();
        second.detach();
        third.detach();
        sched.close();
    }
    // ── 清扫触发面：取消代数 + 扫描纪元（#109/#123）──────────────────────
    //
    // 取消只递增单调代数（O(1)、不取状态锁）；清扫在锁内取代数快照、扫堆
    // 统计真实墓碑数、锁内发布扫描纪元。落在快照之后的取消仍比已发布纪元
    // 新 ⇒ 促成下次扫描，绝不被归零抹掉。

    /// 探针：闭包被丢弃（条目已离开堆且句柄已释放）时计数一次。
    struct DropProbe(Arc<AtomicUsize>);

    impl Drop for DropProbe {
        fn drop(&mut self) {
            self.0.fetch_add(1, AtomicOrd::SeqCst);
        }
    }

    /// #109：清扫扫描定稿后落地的取消不得被「扫描纪元归零」抹掉——它比已
    /// 发布的纪元新，必须促成下一次扫描并最终回收该墓碑。
    ///
    /// 变异判别：把锁内发布改成「扫描后无条件对齐当前代数」（旧实现
    /// `tombstones.store(0)` 的等价形态）⇒ 停靠期间落地的取消被吞，后续 15
    /// 次取消凑不满下限 ⇒ 探针永不被回收，本测试红。
    #[test]
    fn cancellation_racing_compaction_scan_forces_next_scan() {
        let sched = Scheduler::new(Arc::new(MockClock::new()));
        let drops = Arc::new(AtomicUsize::new(0));

        // 16 条待清扫墓碑（1h 后到期）+ 16 条存活条目（2h）+ 1 个探针（0.5h，
        // 堆顶）：堆 33 条、真实墓碑 16 × 4 ≥ 33 ⇒ 首个清扫必重建。
        let mut cancelled = Vec::new();
        for _ in 0..16 {
            let handle = sched
                .try_after(Duration::from_secs(3600), || {})
                .expect("未关闸注册必成");
            assert!(handle.cancel(), "墓碑条目取消成功");
            cancelled.push(handle);
        }
        let mut live = Vec::new();
        for _ in 0..16 {
            live.push(
                sched
                    .try_after(Duration::from_secs(7200), || {})
                    .expect("未关闸注册必成"),
            );
        }
        let probe = DropProbe(Arc::clone(&drops));
        let probe_handle = sched
            .try_after(Duration::from_secs(1800), move || drop(probe))
            .expect("未关闸注册必成");
        // 墓碑句柄先释放：重建摘除条目即回收其任务胞（与探针计数无关）。
        drop(cancelled);
        assert_eq!(sched.live_registrations(), 17, "16 条存活 + 探针");

        sched.shared.reclaim_gate.arm();
        let scanner = {
            let sched = sched.clone();
            thread::spawn(move || sched.tick())
        };
        let entered = sched
            .shared
            .reclaim_gate
            .wait_entered(Duration::from_secs(10));
        // 无论停靠是否成功都先做完再断言：失败时也不得把扫描线程留在闸里。
        let raced = probe_handle.cancel(); // 停靠窗口内落地（不取状态锁）
        drop(probe_handle); // 只剩堆条目持任务胞 ⇒ 探针随条目回收
        sched.shared.reclaim_gate.release();
        let fired = scanner.join().expect("扫描线程无 panic");

        assert!(
            entered,
            "清扫必须停靠在「重建定稿、纪元已发布、尚未解锁」的窗口里"
        );
        assert!(raced, "停靠窗口内的取消必须成功（CAS 线性化点不变）");
        assert_eq!(fired, 0, "无到期条目");
        assert_eq!(
            drops.load(AtomicOrd::SeqCst),
            0,
            "停靠窗口内的取消晚于本次分区 ⇒ 条目留堆（本次快照漏计）"
        );
        assert_eq!(
            sched.next_deadline(),
            Some(sched.shared.clock.now_instant() + Duration::from_secs(1800)),
            "公共面口径不变：堆顶仍可见该惰性墓碑"
        );

        // 补齐下限：停靠窗口那次 + 15 次 = 16 ⇒ 下次清扫按真实堆内墓碑数
        // （16 墓碑 / 17 条）重建并回收探针条目。
        for handle in live.drain(..15) {
            assert!(handle.cancel(), "补齐下限的取消成功");
        }
        assert_eq!(sched.tick(), 0, "无到期条目");
        assert_eq!(
            drops.load(AtomicOrd::SeqCst),
            1,
            "扫描纪元未被归零 ⇒ 下一次扫描回收该墓碑（#109）"
        );
        assert_eq!(sched.live_registrations(), 1, "只剩一条存活注册");
        sched.close();
        assert_eq!(sched.live_registrations(), 0, "关闸后零残留（无容量滞留）");
    }

    // ── #275B 变异锚：reclaim_cancelled 比例阈值/等值点与清扫通知唤醒 ──────
    //
    // #273 首跑 6 只 missed 的逐只锚。阈值短路（||→&&）与比例比较符（<→==、
    // <→<=）由墓碑数/堆规模的精确构造捕获（返回值 + 墓碑闭包析构计数双证）；
    // 清扫通知门（>→==、>→<）由「外部 tick 的重建必须唤醒 park 驱动」捕获。
    //
    // 「>」→「>=」（935:22）经证明为等价变异：控制流到达通知门的前提是两道
    // 早退（代数下限、比例阈值）全部未触发 ⇒ resident ≥ TOMBSTONE_FLOOR(16)
    // 且重建必然摘除全部 resident 条墓碑 ⇒ 该点 reclaimed ≥ 16 > 0 恒真，
    // 「>=」与「>」不可区分（empirical：zero-tick 锚在变异下亦绿）。等价豁免
    // 的独立证明见 reports/2026-12-14-275b-mutation-runner-accounting.md。
    mod reclaim_mutation_anchors {
        use super::*;
        use std::sync::mpsc;

        /// 轮询等条件（1ms 步进、2s 上限——驱动线程是真实时钟面，测试骨架）。
        fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
            let deadline = Instant::now() + Duration::from_secs(2);
            while !ready() {
                assert!(Instant::now() < deadline, "{what}：等超时（2s）");
                std::thread::sleep(Duration::from_millis(1));
            }
        }

        /// 比例不足（16×4=64 < 100）不得重建：绝对下限单独满足没用。
        ///
        /// 变异锚：`||`→`&&` 吞掉短路右侧（左侧已达下限 ⇒ 右侧不再豁免）与
        /// 比例「<」→「==」放行等值点外区间，两者都会越权重建 ⇒ 返回值与
        /// 墓碑析构计数双双变红。
        #[test]
        fn reclaim_ratio_shortfall_keeps_tombstones_in_heap() {
            let sched = Scheduler::new(Arc::new(MockClock::new()));
            let drops = Arc::new(AtomicUsize::new(0));
            let mut tombstones = Vec::new();
            for _ in 0..16 {
                let probe = DropProbe(Arc::clone(&drops));
                tombstones.push(
                    sched
                        .try_after(Duration::from_secs(3600), move || drop(probe))
                        .expect("未关闸注册必成"),
                );
            }
            for handle in &tombstones {
                assert!(handle.cancel(), "墓碑条目取消成功（代数恰达下限 16）");
            }
            // 句柄先释放：TaskCell 只剩堆条目持强引用 ⇒ 重建摘除即析构闭包，
            // 析构计数才能作判据（#109 同款前置）。
            drop(tombstones);
            let mut live = Vec::new();
            for _ in 0..84 {
                live.push(
                    sched
                        .try_after(Duration::from_secs(7200), || {})
                        .expect("未关闸注册必成"),
                );
            }
            assert_eq!(
                sched.reclaim_cancelled(),
                0,
                "16×4=64 < 100：比例阈值不足 ⇒ 不得重建（下限单独满足也不行）"
            );
            assert_eq!(
                drops.load(AtomicOrd::SeqCst),
                0,
                "未重建 ⇒ 墓碑闭包不得析构（堆条目仍持任务胞）"
            );
            for handle in live.drain(..) {
                handle.detach();
            }
            sched.close();
        }

        /// 等值点（16×4==64==堆条目数）必须重建：「<」判据在恰好相等时放行。
        ///
        /// 变异锚：比例「<」→「<=」把等值点误判为不足 ⇒ 拒绝重建 ⇒ 红；
        /// 「==」变异在等值点同样误判 ⇒ 本条兼捕（短路/下限锚另测）。
        #[test]
        fn reclaim_ratio_equality_boundary_rebuilds() {
            let sched = Scheduler::new(Arc::new(MockClock::new()));
            let drops = Arc::new(AtomicUsize::new(0));
            let mut tombstones = Vec::new();
            for _ in 0..16 {
                let probe = DropProbe(Arc::clone(&drops));
                tombstones.push(
                    sched
                        .try_after(Duration::from_secs(3600), move || drop(probe))
                        .expect("未关闸注册必成"),
                );
            }
            for handle in &tombstones {
                assert!(handle.cancel(), "墓碑条目取消成功（代数恰达下限 16）");
            }
            // 句柄先释放：TaskCell 只剩堆条目持强引用 ⇒ 重建摘除即析构闭包，
            // 析构计数才能作判据（#109 同款前置）。
            drop(tombstones);
            let mut live = Vec::new();
            for _ in 0..48 {
                live.push(
                    sched
                        .try_after(Duration::from_secs(7200), || {})
                        .expect("未关闸注册必成"),
                );
            }
            assert_eq!(
                sched.reclaim_cancelled(),
                16,
                "16×4==64==堆条目数：等值点满足比例判据（<）⇒ 重建并回收全部墓碑"
            );
            assert_eq!(
                drops.load(AtomicOrd::SeqCst),
                16,
                "重建 ⇒ 全部墓碑闭包恰析构一次（锁外析构，计数在 reclaim 返回后）"
            );
            for handle in live.drain(..) {
                handle.detach();
            }
            sched.close();
        }

        /// 外部 tick 的重建（reclaimed>0）必须唤醒 park 中的驱动。
        ///
        /// 确定性序：首批 16 靶取消（埋底：deadline 晚于存活锚）⇒ 驱动首圈重建
        /// 停靠 `reclaim_gate`（持状态锁）；窗口内再取消 16 靶——取消不取状态锁
        /// （#109 同款），park 唤醒无法到达（驱动停在闸 cv 上）⇒ 放行后
        /// 留有 delta=16 的第二次重建与 16 条埋底墓碑。放行后驱动锚定 3600s
        /// 存活锚 park（仿钟冻结 ⇒ 永不自然醒）。50ms settle 只为让驱动走完
        /// 「放行 → 锚计算 → park」的 µs 级尾段再注入 tick；红方向无竞态：
        /// 变异（通知收紧为 `==`/`<`）下无任何唤醒源，圈数永不增长。
        ///
        /// 变异锚：`reclaimed > 0` →「==」/「<」都掐掉这次 notify ⇒ park 驱动
        /// 睡到冻结锚 ⇒ 红；放宽为「>=」不改变本场景（由下一条反向锚捕获）。
        #[test]
        fn reclaim_after_external_tick_wakes_parked_driver() {
            let sched = Arc::new(Scheduler::new(Arc::new(MockClock::new())));
            let mut anchors = Vec::new();
            for _ in 0..16 {
                anchors.push(
                    sched
                        .try_after(Duration::from_secs(3600), || {})
                        .expect("未关闸注册必成"),
                );
            }
            let mut targets = Vec::new();
            for _ in 0..32 {
                targets.push(
                    sched
                        .try_after(Duration::from_secs(7200), || {})
                        .expect("未关闸注册必成"),
                );
            }
            for handle in &targets[..16] {
                assert!(handle.cancel(), "首批靶条目取消成功（代数达下限）");
            }
            sched.shared.reclaim_gate.arm();
            let mut worker = sched.spawn_worker();
            assert!(
                sched
                    .shared
                    .reclaim_gate
                    .wait_entered(Duration::from_secs(10)),
                "16 墓碑 ×4=64 ≥ 堆 48 ⇒ 首圈重建必须停靠在门停点"
            );
            for handle in &targets[16..] {
                assert!(handle.cancel(), "门停窗口内靶条目取消成功（通知被闸吞）");
            }
            sched.shared.reclaim_gate.release();
            // settle：驱动完成放行圈（锚计算）并回到 park；红方向无竞态（见 doc）。
            std::thread::sleep(Duration::from_millis(50));
            let before = sched.worker_passes();
            assert!(before >= 1, "驱动至少跑过停靠的那一圈");
            assert_eq!(
                sched.tick(),
                0,
                "无到期条目：本次 tick 只触发第二次重建（回收 16 条埋底墓碑）"
            );
            wait_until(
                "清扫后的 notify 必须唤醒 park 中的驱动（圈数增长）",
                || sched.worker_passes() > before,
            );
            for handle in anchors.drain(..) {
                handle.detach();
            }
            stop_worker_node(&sched.shared, &worker.node);
            if let Some(thread) = worker.thread.take() {
                thread.join().expect("worker 退出");
            }
            drop(worker);
            sched.close();
        }

        /// `reclaimed==0` 的 tick 不得产生任何驱动唤醒（notify 只归重建尾段）。
        ///
        /// 语义守卫（对 #273 六只 missed 不构成判据——清扫 O(1) 早退时通知门
        /// 根本不可达）：钉死「早退路径零虚假唤醒」这一独立不变式。若未来有人
        /// 把 notify 挪进早退路径或加发空闲唤醒，park 驱动会在窗口内多走一圈
        /// ⇒ 红。负向有界窗口（SETTER_BLOCK_LIMIT 同型，OS 实钟）：正确实现
        /// 无任何唤醒源（仿钟冻结、无取消、无到期）⇒ 圈数冻结。
        #[test]
        fn reclaim_zero_tick_does_not_wake_parked_driver() {
            let sched = Arc::new(Scheduler::new(Arc::new(MockClock::new())));
            sched
                .try_after(Duration::from_secs(7200), || {})
                .expect("未关闸注册必成")
                .detach(); // 免 drop-cancel 通知污染唤醒窗口
            let mut worker = sched.spawn_worker();
            wait_until("worker 首圈锚定远期 deadline 并 park", || {
                sched.worker_passes() >= 1
            });
            // settle：圈数 ≥1 只证明驱动起步（圈顶自增在 park 前），50ms 让它走完
            // 首圈锚计算真正进入 park（µs 级尾段）——否则 tick 的变异 notify 落在
            // 驱动半途被吞，红方向失真。
            std::thread::sleep(Duration::from_millis(50));
            let before = sched.worker_passes();
            // std `thread::park[_timeout]` 文档明示允许 spurious wakeup（驱动按粘滞
            // token 复检后重入睡，属合法行为；本测试族另有 ForceSpurious 注入分支把
            // spurious 当一等公民）。因此「圈数严格冻结」在数百毫秒窗上会被合法
            // spurious 误伤（2026-12-24 windows CI 实录）。改为判别式设计：
            //   - 窗内发 3 次 spaced 零回收 tick（各隔 SETTER_BLOCK_LIMIT；驱动 µs 级
            //     重入睡 ⇒ 早退路径若加发 notify，每次 tick 必然各自 +1 圈 = 确定性
            //     3 次唤醒）；
            //   - 容忍 ≤1 次（孤立 spurious），≥2 即红；
            //   - 正确实现误红率 = 窗内出现 ≥2 次孤立 spurious 的概率（≈p²，可忽略）。
            assert_eq!(
                sched.tick(),
                0,
                "无人取消 ⇒ 清扫 O(1) 早退（reclaimed==0）；堆顶远期 ⇒ 不点火"
            );
            let (wake_tx, wake_rx) = mpsc::channel::<usize>();
            let watcher_sched = Arc::clone(&sched);
            let watcher = std::thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_millis(1500);
                let mut last = before;
                let mut wakes = 0usize;
                while Instant::now() < deadline {
                    let now = watcher_sched.worker_passes();
                    if now != last {
                        wakes += (now - last) as usize;
                        last = now;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
                let _ = wake_tx.send(wakes);
            });
            for _ in 0..3 {
                assert_eq!(sched.tick(), 0, "窗口内每次 tick 都必须是零回收早退");
                std::thread::sleep(SETTER_BLOCK_LIMIT);
            }
            let wakes = wake_rx.recv().expect("观察线程必发唤醒计数");
            watcher.join().expect("观察线程退出");
            assert!(
                wakes <= 1,
                "reclaimed==0 的 tick 不得唤醒 park 中的驱动：窗内 {wakes} 次唤醒，超出孤立 spurious 容忍（≤1）"
            );
            stop_worker_node(&sched.shared, &worker.node);
            if let Some(thread) = worker.thread.take() {
                thread.join().expect("worker 退出");
            }
            drop(worker);
            sched.close();
        }
    }

    /// #55：detach 抑制 cancel 但**不得**泄漏 TaskCell 分配——句柄释放后
    /// 调度器清堆 ⇒ 弱引用升级失败（TaskCell 已回收）。
    ///
    /// 断言非恒真：清堆前弱引用必可升级（堆条目持强引用）。
    #[test]
    fn detach_releases_task_cell_after_scheduler_drains_entry() {
        let sched = Scheduler::new(Arc::new(skeleton::clock::MockClock::new()));
        let handle = sched
            .after(Duration::from_secs(3600), || {})
            .expect("未关闸注册必成");
        let weak = Arc::downgrade(&handle.cell);
        handle.detach();
        assert!(
            weak.upgrade().is_some(),
            "堆条目持强引用：此时 TaskCell 必在（断言非恒真）"
        );
        sched.close();
        assert!(
            weak.upgrade().is_none(),
            "detach 后 TaskCell 必被回收（不泄漏分配）"
        );
    }

    /// #87：注入的 OS 创建失败 ⇒ `try_spawn_worker` 原样返回 `io::Error` 的
    /// kind，不 panic、不关闸、不留对 `Scheduler` 的残余所有权。
    ///
    /// 断言非恒真：注入桩必返回 `Err(WouldBlock)`——若实现改回裸
    /// `thread::spawn`（panic）或吞掉错误，本测试红。
    #[test]
    fn try_spawn_worker_returns_original_io_error_without_residue() {
        let sched = Arc::new(Scheduler::with_spawn(
            Arc::new(MockClock::new()),
            |_name, _body| Err(io::Error::from(io::ErrorKind::WouldBlock)),
        ));
        let before = Arc::strong_count(&sched);
        let err = sched
            .try_spawn_worker()
            .err()
            .expect("注入 OS 创建失败必返回 Err（不得 panic）");
        assert_eq!(
            err.kind(),
            io::ErrorKind::WouldBlock,
            "原样返回 OS 错误的 kind（不包装、不改写）"
        );
        assert_eq!(
            Arc::strong_count(&sched),
            before,
            "失败零残留：闭包持有的 Arc<Scheduler> 克隆随闭包丢弃（无泄漏 owner）"
        );
        assert!(!sched.is_closed(), "启动失败不关闸（调度器仍开放）");
        assert_eq!(sched.worker_passes(), 0, "无后台线程 ⇒ 驱动圈数恒 0");
    }

    /// #87：启动失败不污染确定性内核——注册照常受理，显式 `tick()` 仍按
    /// deadline 点火。
    #[test]
    fn failed_spawn_leaves_tick_kernel_intact() {
        let clock = Arc::new(MockClock::new());
        let sched = Arc::new(Scheduler::with_spawn(clock.clone(), |_name, _body| {
            Err(io::Error::from(io::ErrorKind::Other))
        }));
        assert!(sched.try_spawn_worker().is_err(), "注入创建失败必返回 Err");

        let hits = Arc::new(AtomicUsize::new(0));
        let hits2 = Arc::clone(&hits);
        sched
            .after(Duration::from_millis(100), move || {
                hits2.fetch_add(1, AtomicOrd::SeqCst);
            })
            .expect("启动失败不关闸：注册照常受理")
            .detach();
        assert_eq!(sched.live_registrations(), 1, "注册入堆（注册行为不变）");
        assert_eq!(sched.tick(), 0, "未到期不点火");
        clock.advance(Duration::from_millis(100));
        assert_eq!(sched.tick(), 1, "失败后确定性内核照常按 deadline 点火");
        assert_eq!(hits.load(AtomicOrd::SeqCst), 1);
        assert_eq!(
            sched.live_registrations(),
            0,
            "点火即退役（无虚构运行状态）"
        );
        assert_eq!(sched.worker_passes(), 0, "无后台线程：无人推进驱动圈数");
        assert!(!sched.is_closed());
    }

    /// #87：兼容入口 `spawn_worker` 失败带因 panic（消息含 io::Error 的 kind
    /// 并指向 `try_spawn_worker`），且失败路径同样零残留。
    #[test]
    fn spawn_worker_panics_with_io_error_cause_on_failed_os_spawn() {
        let sched = Arc::new(Scheduler::with_spawn(
            Arc::new(MockClock::new()),
            |_name, _body| Err(io::Error::from(io::ErrorKind::WouldBlock)),
        ));
        let before = Arc::strong_count(&sched);
        let payload = catch_unwind(AssertUnwindSafe(|| {
            let _ = sched.spawn_worker();
        }))
        .expect_err("fail-visible 便利入口：OS 创建失败必 panic");
        let msg = payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
            .expect("panic 载荷为格式化字符串");
        assert!(
            msg.contains("WouldBlock"),
            "panic 带因：消息含 io::Error 的 kind（实际：{msg}）"
        );
        assert!(
            msg.contains("try_spawn_worker"),
            "panic 指向恢复面（实际：{msg}）"
        );
        assert_eq!(
            Arc::strong_count(&sched),
            before,
            "panic 前的失败路径同样零残留"
        );
    }

    /// 锁外 Clock（issue#101）：worker 的 park 路径不得在 `shared.state` mutex 下
    /// 调注入时钟。三面各一测：try_lock 探针（每次取样都看到锁可用）、可重入钟
    /// （取样内调 `is_closed`/`next_deadline` 不自锁）、取样窗口内插入更早
    /// deadline（复检 ⇒ 不丢唤醒、不按旧样本长时间晚醒）。
    mod clock_outside_state_lock {
        use super::*;
        use std::sync::TryLockError;
        use std::time::SystemTime;

        /// 轮询等条件（1ms 步进、2s 上限——驱动线程是真实时钟面，测试骨架）。
        fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
            let deadline = Instant::now() + Duration::from_secs(2);
            while !ready() {
                assert!(Instant::now() < deadline, "{what}：等超时（2s）");
                std::thread::sleep(Duration::from_millis(1));
            }
        }

        /// 探针钟：取值委托 `MockClock`；每次取样先对 scheduler 的 `state` mutex
        /// 做 `try_lock`（`WouldBlock` = 本次取样在临界区内 ⇒ 回归信号）。
        struct ProbeClock {
            mock: Arc<MockClock>,
            target: Mutex<Weak<Scheduler>>,
            calls: AtomicU64,
            under_lock: AtomicU64,
        }

        impl ProbeClock {
            fn new(mock: Arc<MockClock>) -> Arc<Self> {
                Arc::new(Self {
                    mock,
                    target: Mutex::new(Weak::new()),
                    calls: AtomicU64::new(0),
                    under_lock: AtomicU64::new(0),
                })
            }

            fn observe(&self) {
                self.calls.fetch_add(1, AtomicOrd::SeqCst);
                let weak = self.target.lock().expect("probe 目标调度器锁").clone();
                if let Some(sched) = weak.upgrade() {
                    match sched.shared.state.try_lock() {
                        Ok(_) | Err(TryLockError::Poisoned(_)) => {}
                        Err(TryLockError::WouldBlock) => {
                            self.under_lock.fetch_add(1, AtomicOrd::SeqCst);
                        }
                    }
                }
            }
        }

        impl Clock for ProbeClock {
            fn now_instant(&self) -> Instant {
                self.observe();
                self.mock.now_instant()
            }

            fn now_system(&self) -> SystemTime {
                self.mock.now_system()
            }
        }

        /// #101：worker 的 park 路径每次时钟取样都在 `state` mutex 之外。
        /// 判定窗口 = worker 稳定运行到停信标置位之前（停止协议本身要由测试线程
        /// 持 `state`，那段时间不属被测行为）。
        #[test]
        fn worker_park_reads_clock_outside_state_mutex() {
            let mock = Arc::new(MockClock::new());
            let clock = ProbeClock::new(Arc::clone(&mock));
            let sched = Arc::new(Scheduler::new(Arc::clone(&clock) as Arc<dyn Clock>));
            *clock.target.lock().expect("probe 目标调度器锁") = Arc::downgrade(&sched);

            // 冻结仿钟上的 +1ms deadline：worker 反复 park（真实 1ms/圈）⇒
            // park 分支的取样必然走过（mock 不推进，任务不点火）。
            let handle = sched
                .after(Duration::from_millis(1), || {})
                .expect("未关闸注册必成");
            let mut worker = sched.spawn_worker();
            wait_until("worker 跑过三圈", || sched.worker_passes() >= 3);
            let calls = clock.calls.load(AtomicOrd::SeqCst);
            // 判定窗口在此封口：下面的停止协议必须由**测试线程**持 `state`
            // （同 `WorkerHandle::drop`），而 worker 退出那一圈仍会在锁外取样
            // （`worker_loop` 的 `now` 在 `lock(state)` 之前）——停止之后再读
            // 计数，就会把「测试自己持锁」记成「worker 锁内取样」。
            let under_lock = clock.under_lock.load(AtomicOrd::SeqCst);
            // Stop this worker without Scheduler::close(): close() takes the same
            // state mutex from the test thread and can make the probe's try_lock
            // observe unrelated cross-thread contention as a false "clock under
            // lock" positive. Mirror WorkerHandle::drop's lock/flag/wakeup protocol,
            // then join explicitly so the test still proves worker termination.
            stop_worker_node(&sched.shared, &worker.node);
            if let Some(thread) = worker.thread.take() {
                thread.join().expect("worker exits after stop signal");
            }
            drop(worker);
            handle.detach();

            assert!(calls >= 3, "park 路径确实取过样（实际 {calls} 次）");
            assert_eq!(
                under_lock, 0,
                "worker 的 Clock 取样不得在 state mutex 内（稳定窗口内的 {calls} 次取样）"
            );
        }

        /// 探针鉴别力对照：**故意**持 state 锁取样 ⇒ 探针必须记到 `WouldBlock`
        /// （证明上面那个「0 次」不是探针失效的空断言）。
        #[test]
        fn probe_detects_clock_read_inside_state_mutex() {
            let mock = Arc::new(MockClock::new());
            let clock = ProbeClock::new(Arc::clone(&mock));
            let sched = Arc::new(Scheduler::new(Arc::clone(&clock) as Arc<dyn Clock>));
            *clock.target.lock().expect("probe 目标调度器锁") = Arc::downgrade(&sched);

            let g = lock(&sched.shared.state);
            let _ = clock.now_instant();
            drop(g);

            assert_eq!(clock.calls.load(AtomicOrd::SeqCst), 1);
            assert_eq!(
                clock.under_lock.load(AtomicOrd::SeqCst),
                1,
                "对照：锁内取样必须被探针抓到（否则上面的 0 次无意义）"
            );
        }

        /// 可重入钟：取样内调同一调度器的 `is_closed`/`next_deadline`——park 路径
        /// 不得自锁。先 `try_lock` 判可用性：锁内取样在这里确定性失败，而不是
        /// 挂死测试进程。
        struct ReentrantClock {
            mock: Arc<MockClock>,
            target: Mutex<Weak<Scheduler>>,
            /// 锁内取样计数。**禁直接 panic**：判定窗口必须排除测试自身的持锁
            /// 动作（`worker.join()` 会 `Scheduler::close()`，同持 state）——否则
            /// worker 退出那一圈的锁外取样会被误判成回归（CI 实测红）。
            under_lock: AtomicU64,
        }

        impl ReentrantClock {
            fn new(mock: Arc<MockClock>) -> Arc<Self> {
                Arc::new(Self {
                    mock,
                    target: Mutex::new(Weak::new()),
                    under_lock: AtomicU64::new(0),
                })
            }
        }

        impl Clock for ReentrantClock {
            fn now_instant(&self) -> Instant {
                let weak = self.target.lock().expect("probe 目标调度器锁").clone();
                if let Some(sched) = weak.upgrade() {
                    if let Err(TryLockError::WouldBlock) = sched.shared.state.try_lock() {
                        self.under_lock.fetch_add(1, AtomicOrd::SeqCst);
                    }
                    let _ = sched.is_closed();
                    let _ = sched.next_deadline();
                }
                self.mock.now_instant()
            }

            fn now_system(&self) -> SystemTime {
                self.mock.now_system()
            }
        }

        #[test]
        fn reentrant_clock_can_query_same_scheduler() {
            let mock = Arc::new(MockClock::new());
            let clock = ReentrantClock::new(Arc::clone(&mock));
            let sched = Arc::new(Scheduler::new(Arc::clone(&clock) as Arc<dyn Clock>));
            *clock.target.lock().expect("probe 目标调度器锁") = Arc::downgrade(&sched);

            sched
                .after(Duration::from_millis(1), || {})
                .expect("注册必成")
                .detach();
            let worker = sched.spawn_worker();
            let deadline = Instant::now() + Duration::from_secs(2);
            while sched.worker_passes() < 2 && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
            // 判定窗口在此封口：join = close（测试线程持 state），其后的退出圈
            // 取样不属被测的 park 路径。
            let under_lock = clock.under_lock.load(AtomicOrd::SeqCst);
            worker.join(); // worker 侧 panic 原样重抛（fail-visible）
            assert!(
                sched.worker_passes() >= 2,
                "worker 应在取样处不自锁地跑过两圈"
            );
            assert_eq!(
                under_lock, 0,
                "Clock 在 scheduler state mutex 内执行（issue#101 回归）"
            );
        }

        /// 闸钟：委托 `MockClock`；`armed` 时在取样处闸住 worker 并通知测试，由
        /// 测试放行——精确构造「worker 已取到时间样本、尚未拿 state 锁」的窗口
        /// （不用 sleep 控交错）。
        struct GateClock {
            mock: Arc<MockClock>,
            armed: AtomicBool,
            at_gate: Arc<(Mutex<bool>, Condvar)>,
            release: Arc<(Mutex<bool>, Condvar)>,
        }

        impl GateClock {
            fn new(mock: Arc<MockClock>) -> Arc<Self> {
                Arc::new(Self {
                    mock,
                    armed: AtomicBool::new(false),
                    at_gate: Arc::new((Mutex::new(false), Condvar::new())),
                    release: Arc::new((Mutex::new(false), Condvar::new())),
                })
            }

            fn arm(&self) {
                self.armed.store(true, AtomicOrd::SeqCst);
            }

            fn wait_at_gate(&self) {
                let deadline = Instant::now() + Duration::from_secs(2);
                let mut at = self.at_gate.0.lock().expect("gate");
                while !*at {
                    let left = deadline.saturating_duration_since(Instant::now());
                    assert!(!left.is_zero(), "worker 未在取样处闸住（等超时）");
                    let (g, _) = self.at_gate.1.wait_timeout(at, left).expect("gate");
                    at = g;
                }
            }

            fn release(&self) {
                *self.release.0.lock().expect("gate") = true;
                self.release.1.notify_all();
            }
        }

        impl Clock for GateClock {
            fn now_instant(&self) -> Instant {
                if self.armed.swap(false, AtomicOrd::SeqCst) {
                    *self.at_gate.0.lock().expect("gate") = true;
                    self.at_gate.1.notify_all();
                    let mut rel = self.release.0.lock().expect("gate");
                    while !*rel {
                        rel = self.release.1.wait(rel).expect("gate");
                    }
                }
                self.mock.now_instant()
            }

            fn now_system(&self) -> SystemTime {
                self.mock.now_system()
            }
        }

        /// #101 丢唤醒交错：worker 取到旧样本后、拿锁前插入更早 deadline ⇒ 复检
        /// 必须看见并回主循环（否则按旧锚 park：既丢这次唤醒又长时间晚醒）。
        /// 放行后**不再有任何 notify**——能按期点火只能靠复检。
        #[test]
        fn earlier_deadline_inserted_while_sampling_is_not_missed() {
            let mock = Arc::new(MockClock::new());
            let clock = GateClock::new(Arc::clone(&mock));
            let sched = Arc::new(Scheduler::new(Arc::clone(&clock) as Arc<dyn Clock>));

            sched
                .after(Duration::from_secs(5), || {})
                .expect("注册必成")
                .detach();
            let fired = Arc::new(AtomicU64::new(0));
            let fired2 = Arc::clone(&fired);
            clock.arm();
            let worker = sched.spawn_worker();

            clock.wait_at_gate(); // worker 已取到样本，尚未拿 state 锁
            sched
                .after(Duration::from_millis(1), move || {
                    fired2.fetch_add(1, AtomicOrd::SeqCst);
                })
                .expect("注册必成")
                .detach();
            clock.release();
            // 虚拟钟越过更早 deadline；此后**不 notify**（丢唤醒面全靠复检）。
            mock.advance(Duration::from_millis(2));

            let deadline = Instant::now() + Duration::from_millis(500);
            while fired.load(AtomicOrd::SeqCst) == 0 && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
            worker.join();
            assert_eq!(
                fired.load(AtomicOrd::SeqCst),
                1,
                "取样窗口内入堆的更早 deadline 必须被复检看见（缺复检 ⇒ 只能等满 5s 锚）"
            );
        }
        /// #52 flake 第五支回归（CI run 50807294498）：取消最早 deadline 的
        /// CAS 落在「锚已按 PENDING 堆顶算出、wait 未进」窗口 ⇒ 锁外 notify
        /// 空放，驱动按陈旧锚睡满 5s，墓碑不被剪除（scheduler_bounded_
        /// admission 集成面间歇红）。闸钟停 worker 于取样处（issue#101 同款
        /// 确定性交错——此刻堆顶仍 PENDING、锚已定），窗口内落地取消；放行
        /// 后**不再有任何 notify**——能剪墓碑只能靠 park 前的堆顶终态复检。
        /// 变异判别：删 park 分支墓碑双检 ⇒ 本条红（等满陈旧锚）。
        #[test]
        fn cancelled_earliest_deadline_while_sampling_is_not_missed() {
            let mock = Arc::new(MockClock::new());
            let clock = GateClock::new(Arc::clone(&mock));
            let sched = Arc::new(Scheduler::new(Arc::clone(&clock) as Arc<dyn Clock>));

            let handle = sched
                .after(Duration::from_secs(5), || {})
                .expect("注册必成");
            clock.arm();
            let worker = sched.spawn_worker();

            clock.wait_at_gate(); // 锚已按 PENDING 堆顶算出（+5s），尚未拿 state 锁
            assert!(handle.cancel(), "取消堆顶：CAS 在状态锁外落地（#109 契约）");
            clock.release();
            // 放行后无任何 notify 源（虚拟钟冻结、无注册/清扫通知）：
            // 剪墓碑全靠 park 前复检。
            let deadline = Instant::now() + Duration::from_millis(500);
            let mut pruned = false;
            while Instant::now() < deadline {
                if sched.next_deadline().is_none() {
                    pruned = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            worker.join(); // worker 侧 panic 原样重抛（fail-visible）
            assert!(
                pruned,
                "取样窗口内落地的取消必须被 park 前复检看见（缺复检 ⇒ 睡满 5s 陈旧锚）"
            );
        }

        /// panic 钟：在取样处 panic——锁外展开 ⇒ 不投毒状态锁；panic 原样传播
        /// 出 worker（`join` 重抛），调度器仍可注册/点火（确定性内核不受影响）。
        struct PanicClock {
            mock: Arc<MockClock>,
            target: Mutex<Weak<Scheduler>>,
            armed: AtomicBool,
            panicked: AtomicBool,
            panicked_under_lock: AtomicU64,
        }

        impl PanicClock {
            fn new(mock: Arc<MockClock>) -> Arc<Self> {
                Arc::new(Self {
                    mock,
                    target: Mutex::new(Weak::new()),
                    armed: AtomicBool::new(false),
                    panicked: AtomicBool::new(false),
                    panicked_under_lock: AtomicU64::new(0),
                })
            }
        }

        impl Clock for PanicClock {
            fn now_instant(&self) -> Instant {
                if self.armed.swap(false, AtomicOrd::SeqCst) {
                    let weak = self.target.lock().expect("probe 目标调度器锁").clone();
                    if let Some(sched) = weak.upgrade() {
                        if matches!(sched.shared.state.try_lock(), Err(TryLockError::WouldBlock)) {
                            self.panicked_under_lock.fetch_add(1, AtomicOrd::SeqCst);
                        }
                    }
                    self.panicked.store(true, AtomicOrd::SeqCst);
                    panic!("clock boom（锁外展开）");
                }
                self.mock.now_instant()
            }

            fn now_system(&self) -> SystemTime {
                self.mock.now_system()
            }
        }

        #[test]
        fn clock_panic_expands_outside_state_mutex_and_scheduler_stays_usable() {
            let mock = Arc::new(MockClock::new());
            let clock = PanicClock::new(Arc::clone(&mock));
            let sched = Arc::new(Scheduler::new(Arc::clone(&clock) as Arc<dyn Clock>));
            *clock.target.lock().expect("probe 目标调度器锁") = Arc::downgrade(&sched);

            sched
                .after(Duration::from_secs(60), || {})
                .expect("注册必成")
                .detach();
            clock.armed.store(true, AtomicOrd::SeqCst);
            let worker = sched.spawn_worker();

            let deadline = Instant::now() + Duration::from_secs(2);
            while !clock.panicked.load(AtomicOrd::SeqCst) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(
                clock.panicked.load(AtomicOrd::SeqCst),
                "worker 应在取样处 panic"
            );
            assert_eq!(
                clock.panicked_under_lock.load(AtomicOrd::SeqCst),
                0,
                "clock panic 必须在 state mutex 之外展开"
            );

            // 调度器仍可用：注册 + 显式点火照常（panic 不破坏确定性内核）。
            let fired = Arc::new(AtomicU64::new(0));
            let fired2 = Arc::clone(&fired);
            sched
                .after(Duration::ZERO, move || {
                    fired2.fetch_add(1, AtomicOrd::SeqCst);
                })
                .expect("panic 后调度器仍开放")
                .detach();
            assert_eq!(sched.tick(), 1, "panic 后显式点火照常");
            assert_eq!(fired.load(AtomicOrd::SeqCst), 1);

            let joined = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| worker.join()));
            assert!(
                joined.is_err(),
                "worker 侧 clock panic 原样传播（join 重抛）"
            );
        }
    }

    // ── Z（Owner + Backup Wake Protocol）协议与注入缝单测（全部 SystemClock + 真 worker，G29-D11）──
    mod z_protocol {
        use std::sync::mpsc;

        use skeleton::clock::SystemClock;

        use super::*;

        fn ms(n: u64) -> Duration {
            Duration::from_millis(n)
        }

        fn wait_until_z(what: &str, mut ready: impl FnMut() -> bool) {
            let deadline = Instant::now() + Duration::from_secs(3);
            while !ready() {
                assert!(Instant::now() < deadline, "{what}：超时（3s 工程阈值/SLO）");
                thread::sleep(Duration::from_millis(2));
            }
        }

        fn cond_gate() -> Arc<(Mutex<bool>, Condvar)> {
            Arc::new((Mutex::new(false), Condvar::new()))
        }

        fn open_gate(g: &Arc<(Mutex<bool>, Condvar)>) {
            *g.0.lock().unwrap_or_else(PoisonError::into_inner) = true;
            g.1.notify_all();
        }

        /// panic 兜底开门：测试断言失败展开时也不把 worker 永久留在回调门上。
        struct OpenOnDrop(Arc<(Mutex<bool>, Condvar)>);

        impl Drop for OpenOnDrop {
            fn drop(&mut self) {
                open_gate(&self.0);
            }
        }

        /// 先 `sched.close()` 关闸唤醒全部在册 worker，再逐个 join（顺序禁反）。
        fn join_raw_threads(handles: &mut [WorkerHandle], sched: &Scheduler) {
            sched.close();
            for h in handles.iter_mut() {
                if let Some(t) = h.thread.take() {
                    t.join().expect("worker 线程正常退出");
                }
            }
        }

        /// T-Z2 形态：owner_arm_hook 停在 ⑦→⑧（Gate 已释放）窗，窗内 register
        /// 不被 Gate 阻塞且 sticky token 使随后 park 立即返回。
        #[test]
        fn z_owner_arm_hook_window_token_covers_park() {
            let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
            sched
                .after(Duration::from_secs(60), || {})
                .expect("注册远锚成功")
                .detach();
            sched.shared.z_test.owner_arm_hook.arm();
            let worker = sched.spawn_worker();
            assert!(
                sched
                    .shared
                    .z_test
                    .owner_arm_hook
                    .wait_entered(Duration::from_secs(3)),
                "owner 必须停靠在 ⑦→⑧ 窗"
            );
            // 若 ⑦→⑧ 窗仍持 Gate，本 register 会阻塞（有界 join 由后续超时暴露）。
            let fired = Arc::new(AtomicU64::new(0));
            let f2 = Arc::clone(&fired);
            sched
                .after(ms(20), move || {
                    f2.fetch_add(1, AtomicOrd::SeqCst);
                })
                .expect("窗内注册成功")
                .detach();
            let cancelled_fired = Arc::new(AtomicU64::new(0));
            let cf2 = Arc::clone(&cancelled_fired);
            let h_cancel = sched
                .after(Duration::from_millis(150), move || {
                    cf2.fetch_add(1, AtomicOrd::SeqCst);
                })
                .expect("注册待取消条目成功");
            assert!(h_cancel.cancel(), "窗内 cancel 成功");
            let passes0 = sched.worker_passes();
            sched.shared.z_test.owner_arm_hook.release();
            wait_until_z(
                "sticky token 使 owner 立即重算并点火早锚 D",
                || fired.load(AtomicOrd::SeqCst) == 1,
            );
            // 回调效果可见 ≠ 下一圈簿记已落账：worker_passes 下一轮自增用有界轮询。
            wait_until_z("owner 醒后圈数推进且保持唯一 owner", || {
                sched.worker_passes() > passes0
                    && sched.shared.gate_owner_id() == Some(worker.node.id)
            });
            assert_eq!(
                sched.shared.gate_owner_id(),
                Some(worker.node.id),
                "T-Z2 后仍为 TimerOwner"
            );
            assert_eq!(cancelled_fired.load(AtomicOrd::SeqCst), 0, "窗内取消项未火");
            assert!(
                sched.shared.check_gate_invariants(),
                "INV-SLOT/INV-BACKUP 成立"
            );
            drop(worker); // P4′ 停本 worker
            sched.close();
        }

        /// E1 选举唯一性 + INV-BACKUP + P4′ stop backup 后 E3 同 CS 重选。
        #[test]
        fn z_e1_unique_backup_and_e3_reelects_on_stop() {
            let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
            let hold = cond_gate();
            let entered = Arc::new(AtomicBool::new(false));
            let e2 = Arc::clone(&entered);
            let h2 = Arc::clone(&hold);
            sched
                .after(Duration::ZERO, move || {
                    e2.store(true, AtomicOrd::SeqCst);
                    let mut b = h2.0.lock().unwrap_or_else(PoisonError::into_inner);
                    while !*b {
                        b = h2.1.wait(b).unwrap_or_else(PoisonError::into_inner);
                    }
                })
                .expect("注册 owner 占用任务成功")
                .detach();
            let mut workers = vec![
                sched.spawn_worker(),
                sched.spawn_worker(),
                sched.spawn_worker(),
            ];
            let _gate_guard = OpenOnDrop(Arc::clone(&hold));
            wait_until_z("owner callback 已进窗", || {
                entered.load(AtomicOrd::SeqCst)
            });
            wait_until_z("两名非 owner 入表且选出恰一 backup", || {
                sched.shared.gate_waiter_len() == 2 && sched.shared.backup_armed_count() == 1
            });
            assert_eq!(sched.shared.backup_armed_count(), 1);
            let owner_id = sched.shared.gate_owner_id();
            assert!(owner_id.is_some());
            assert!(sched.shared.check_gate_invariants());

            let b_id = sched.shared.gate_backup_id().expect("backup 在册");
            let target_idx = workers
                .iter()
                .position(|w| w.node.id == b_id)
                .expect("backup 对应已 spawn 句柄");
            let target_node = Arc::clone(&workers[target_idx].node);
            let stopped_handle = workers.remove(target_idx); // 真 drop WorkerHandle 走 P4′
            drop(stopped_handle);

            // P4′③ 同 CS E3：余表非空且 owner busy ⇒ 提升余表为 backup 并 unpark。
            wait_until_z("E3 重选出非退出者的新 backup", || {
                sched.shared.gate_backup_id().is_some_and(|id| id != b_id)
            });
            assert_eq!(
                sched.shared.gate_owner_id(),
                owner_id,
                "backup stop 不改 timer_owner"
            );
            assert_eq!(sched.shared.gate_waiter_len(), 1, "旧 backup 已 O(1) 摘槽");
            assert!(sched.shared.check_gate_invariants());
            wait_until_z("被 stop 的旧 backup 线程 P6′ 后退出", || {
                target_node.role() == Role::Exited
            });

            open_gate(&hold);
            join_raw_threads(&mut workers, &sched);
        }

        /// T-ZB2a + T-ZB2b(i)：空堆 backup 无限 park 零周期醒（窗内 H2 读与
        /// unpark 均零增量）；空堆→非空 register 站点唤醒 backup 领取并在
        /// owner 回调仍持住时点火新条目。
        #[test]
        fn z_empty_heap_infinite_park_and_register_wake() {
            let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
            let hold = cond_gate();
            let entered = Arc::new(AtomicBool::new(false));
            let e2 = Arc::clone(&entered);
            let h2 = Arc::clone(&hold);
            sched
                .after(Duration::ZERO, move || {
                    e2.store(true, AtomicOrd::SeqCst);
                    let mut b = h2.0.lock().unwrap_or_else(PoisonError::into_inner);
                    while !*b {
                        b = h2.1.wait(b).unwrap_or_else(PoisonError::into_inner);
                    }
                })
                .expect("注册成功")
                .detach();
            let mut workers = vec![sched.spawn_worker()];
            let _gate_guard = OpenOnDrop(Arc::clone(&hold));
            wait_until_z("owner A 持住回调", || entered.load(AtomicOrd::SeqCst));
            workers.push(sched.spawn_worker());
            wait_until_z("B 当选 backup", || {
                sched.shared.backup_armed_count() == 1
                    && workers[1].node.park_state.load(AtomicOrd::Relaxed)
            });
            let b_id = sched.shared.gate_backup_id().expect("B 为 backup");
            assert_eq!(workers[1].node.id, b_id);
            let b_node = Arc::clone(&workers[1].node);

            // 先 settle 让 B 完全进入 H5 无限 park，再封零周期窗。
            thread::sleep(ms(30));
            assert!(
                b_node.park_state.load(AtomicOrd::Relaxed),
                "B 仍在无限 park 中（未被周期哨兵唤醒）"
            );
            let unparks0 = b_node.unpark_count.load(AtomicOrd::Relaxed);
            let h2_reads0 = sched
                .shared
                .z_test
                .h2_state_read_seq
                .load(AtomicOrd::Relaxed);
            thread::sleep(ms(80));
            assert_eq!(
                b_node.unpark_count.load(AtomicOrd::Relaxed),
                unparks0,
                "空堆零站点期间 backup unpark 增量必须为 0"
            );
            assert_eq!(
                sched
                    .shared
                    .z_test
                    .h2_state_read_seq
                    .load(AtomicOrd::Relaxed),
                h2_reads0,
                "空堆无限 park 不得有周期重臂（H2 读增量须为 0）"
            );
            assert!(sched.shared.check_gate_invariants());

            // 空堆→非空：站点 1 唤醒 B，B 在 owner A 仍阻塞时领取并点火。
            let fired = Arc::new(AtomicU64::new(0));
            let f2 = Arc::clone(&fired);
            sched
                .after(ms(30), move || {
                    f2.fetch_add(1, AtomicOrd::SeqCst);
                })
                .expect("注册近任务成功")
                .detach();
            wait_until_z(
                "backup B 在 owner 忙时经新 deadline 臂领取点火",
                || fired.load(AtomicOrd::SeqCst) == 1,
            );
            assert!(sched.shared.backup_armed_count() <= 1);
            assert!(sched.shared.check_gate_invariants());

            open_gate(&hold);
            join_raw_threads(&mut workers, &sched);
        }

        /// T-ZB2b(ii) 站点 4（Every 重臂）判别场景：B 领取 Every 后 E3 提升 C，
        /// C 于 H2 读得空堆 None 进入无限 park；B 回调返回重臂 push ⇒ 站点 4
        /// 必须唤醒 C，使 T@next 在 owner A 未返回前点火（M-ZC-f 红点形态）。
        #[test]
        fn z_site4_every_rearm_wakes_infinite_parked_backup() {
            let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
            let gate_a = cond_gate();
            let a_entered = Arc::new(AtomicBool::new(false));
            let (ae2, ga2) = (Arc::clone(&a_entered), Arc::clone(&gate_a));
            sched
                .after(Duration::ZERO, move || {
                    ae2.store(true, AtomicOrd::SeqCst);
                    let mut b = ga2.0.lock().unwrap_or_else(PoisonError::into_inner);
                    while !*b {
                        b = ga2.1.wait(b).unwrap_or_else(PoisonError::into_inner);
                    }
                })
                .expect("owner A 占用任务注册成功")
                .detach();
            let mut workers = vec![sched.spawn_worker()];
            let _ga_guard = OpenOnDrop(Arc::clone(&gate_a));
            wait_until_z("A 已忙", || a_entered.load(AtomicOrd::SeqCst));

            // B 先 spawn 成唯一 waiter ⇒ E1 backup；C 后 spawn ⇒ plain。
            workers.push(sched.spawn_worker());
            wait_until_z("B 为唯一 waiter 且当选 backup", || {
                sched.shared.gate_waiter_len() == 1 && sched.shared.backup_armed_count() == 1
            });
            workers.push(sched.spawn_worker());
            wait_until_z("C 以 plain 入表（backup 唯一性保持）", || {
                sched.shared.gate_waiter_len() == 2
                    && sched.shared.backup_armed_count() == 1
                    && workers[2].node.park_state.load(AtomicOrd::Relaxed)
            });
            assert!(sched.shared.check_gate_invariants());

            let b_gate = cond_gate();
            let _bg_guard = OpenOnDrop(Arc::clone(&b_gate));
            let t_hits = Arc::new(AtomicU64::new(0));
            let (th2, bg2) = (Arc::clone(&t_hits), Arc::clone(&b_gate));
            sched
                .every(ms(60), move || {
                    th2.fetch_add(1, AtomicOrd::SeqCst);
                    let mut b = bg2.0.lock().unwrap_or_else(PoisonError::into_inner);
                    while !*b {
                        b = bg2.1.wait(b).unwrap_or_else(PoisonError::into_inner);
                    }
                })
                .expect("Every 注册成功")
                .detach();

            // B（backup）被站点 1 定向唤醒并领取 T（C 为 plain 不被站点 1 unpark，
            // A 仍持 gate_a）。B 回调挂 b_gate ⇒ 堆在 B 回调窗内为空。
            wait_until_z("B 领取 T 首次点火并进回调门", || {
                t_hits.load(AtomicOrd::SeqCst) == 1
            });
            let c_node = Arc::clone(&workers[2].node);
            wait_until_z("E3 提升 C 为新 backup（owner 仍 A）", || {
                sched.shared.gate_backup_id() == Some(c_node.id)
                    && sched.shared.gate_owner_id().is_some()
            });
            wait_until_z(
                "C 在空堆上进入 H5 睡态（d_b=None 无限 park）",
                || c_node.park_state.load(AtomicOrd::Relaxed),
            );
            thread::sleep(ms(30));
            assert!(
                c_node.park_state.load(AtomicOrd::Relaxed),
                "C 在无限 park 未自旋"
            );
            let c_unparks0 = c_node.unpark_count.load(AtomicOrd::Relaxed);
            let gen0 = lock_gate(&sched.shared.gate).generation;

            open_gate(&b_gate); // B 重臂 push T_next ⇒ 站点 4 通知
            wait_until_z(
                "站点 4 唤醒 C 并在 owner A 未返回时点火 T@next",
                || t_hits.load(AtomicOrd::SeqCst) >= 2,
            );
            assert!(c_node.unpark_count.load(AtomicOrd::Relaxed) > c_unparks0);
            assert!(
                lock_gate(&sched.shared.gate).generation > gen0,
                "站点 4 gen++ 必进"
            );
            assert!(sched.shared.backup_armed_count() <= 1);
            assert!(sched.shared.check_gate_invariants());

            open_gate(&gate_a);
            join_raw_threads(&mut workers, &sched);
        }

        /// ForceSpurious 接缝 + τ0_sp 停靠 + 三相 discharged + H5 三源账恒等式
        /// + M-ZC-h 跨 H5 必经 H2 重读序探针。
        #[test]
        fn z_force_spurious_discharge_and_h2_recheck_ledger() {
            let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
            let hold = cond_gate();
            let entered = Arc::new(AtomicBool::new(false));
            let (e2, h2g) = (Arc::clone(&entered), Arc::clone(&hold));
            sched
                .after(Duration::ZERO, move || {
                    e2.store(true, AtomicOrd::SeqCst);
                    let mut b = h2g.0.lock().unwrap_or_else(PoisonError::into_inner);
                    while !*b {
                        b = h2g.1.wait(b).unwrap_or_else(PoisonError::into_inner);
                    }
                })
                .expect("占用任务注册成功")
                .detach();
            sched
                .after(Duration::from_secs(60), || {})
                .expect("远锚注册成功")
                .detach();
            let mut workers = vec![sched.spawn_worker()];
            let _gate_guard = OpenOnDrop(Arc::clone(&hold));
            wait_until_z("owner A 忙", || entered.load(AtomicOrd::SeqCst));
            workers.push(sched.spawn_worker());
            wait_until_z("B 当选 backup 且进 H5 睡态", || {
                sched.shared.backup_armed_count() == 1
                    && workers[1].node.park_state.load(AtomicOrd::Relaxed)
            });
            thread::sleep(ms(20));
            let zt = &sched.shared.z_test;
            let tok0 = zt.tok_ret_cnt.load(AtomicOrd::Relaxed);
            let sp0 = zt.sp_ret_cnt.load(AtomicOrd::Relaxed);
            let tot0 = zt.h5_return_total.load(AtomicOrd::Relaxed);

            zt.tau0_sp_dock.arm();
            zt.arm_force_spurious();
            // B 当前可能已在 OS park_timeout 内（已过 gate_park 检查点）⇒ 定向 unpark
            // 唤醒本轮 sleep 使其回 H1–H5 重臂并在下一次 gate_park 消费注入令牌。
            unpark_node(&workers[1].node);
            assert!(
                zt.tau0_sp_dock.wait_entered(Duration::from_secs(3)),
                "须停在 τ0_sp"
            );
            assert_eq!(
                zt.sp_ret_cnt.load(AtomicOrd::Relaxed),
                sp0 + 1,
                "sp_ret_cnt 恰 +1"
            );
            assert_eq!(
                zt.tok_ret_cnt.load(AtomicOrd::Relaxed),
                zt.tok_ret_at_sp_return.load(AtomicOrd::Relaxed),
                "spurious 返回时 token 消费计数不变（tok_consume_cnt_after == before）"
            );
            assert!(zt.tok_ret_cnt.load(AtomicOrd::Relaxed) >= tok0);
            assert!(zt.h5_return_total.load(AtomicOrd::Relaxed) > tot0);
            assert_eq!(
                zt.h5_return_total.load(AtomicOrd::Relaxed),
                zt.tok_ret_cnt.load(AtomicOrd::Relaxed)
                    + zt.timeout_ret_cnt.load(AtomicOrd::Relaxed)
                    + zt.sp_ret_cnt.load(AtomicOrd::Relaxed),
                "τ0 处三源恒等式成立"
            );
            assert_eq!(
                zt.backup_phase.load(AtomicOrd::Relaxed),
                ArmPhase::Discharged as u8,
                "spurious 返回后第一语句即 discharged"
            );
            let h2_at_sp = zt.last_h2_seq_at_spurious_return.load(AtomicOrd::Relaxed);
            assert!(sched.shared.check_gate_invariants());

            zt.tau0_sp_dock.release();
            wait_until_z(
                "spurious 后下一次进入 H5 前已完成新 H2 State 重读",
                || zt.last_h5_entry_h2_seq.load(AtomicOrd::Relaxed) > h2_at_sp,
            );
            assert!(zt.h2_state_read_seq.load(AtomicOrd::Relaxed) > h2_at_sp);
            assert_eq!(
                zt.h5_return_total.load(AtomicOrd::Relaxed),
                zt.tok_ret_cnt.load(AtomicOrd::Relaxed)
                    + zt.timeout_ret_cnt.load(AtomicOrd::Relaxed)
                    + zt.sp_ret_cnt.load(AtomicOrd::Relaxed),
                "H5 三源返回恒等式 h5_return_total == tok + timeout + sp"
            );
            let (arm_gen, g_gen) = (
                zt.backup_arm_gen.load(AtomicOrd::Relaxed),
                lock_gate(&sched.shared.gate).generation,
            );
            assert!(
                arm_gen > 0 && arm_gen <= g_gen,
                "backup_arm_gen 为最近提交代"
            );
            // 放行后再进入一次完整 H1–H5 后核对：任意两次 H5 入口之间必经新 H2（M-ZC-g/h）。
            thread::sleep(ms(20));
            assert_eq!(
                zt.h5_without_h2_reentry.load(AtomicOrd::Relaxed),
                0,
                "M-ZC-g/h：两次 H5 进入之间必有 H2 State 重读（禁 H5→H5 直回路）"
            );

            open_gate(&hold);
            join_raw_threads(&mut workers, &sched);
        }

        /// 取消账本独立性与 #109 契约：CAS 赢家锁外 cancel_epoch+1 且 Gate
        /// PM-F1 真实 worker 判别守卫：墓碑在 pre-Gate 剪堆之后才落进堆 ⇒ worker
        /// 必走 Gate⊃State 内的 `PruneOne` 分支；其捕获物 `Drop` 在 worker 线程执行时
        /// 对 Gate 与 State 调 `try_lock` 必须双双 Ok（若 `Drop` 仍在 Gate CS 内执行，
        /// 非重入 std Mutex 的 `try_lock` 必返 `WouldBlock` ⇒ 计数不增 ⇒ 测试红）。
        #[test]
        fn z_pm_f1_prune_one_drops_outside_gate_cs_on_worker() {
            struct LockCheckDrop {
                target: std::sync::Weak<Scheduler>,
                outside_ok: Arc<AtomicUsize>,
            }
            impl Drop for LockCheckDrop {
                fn drop(&mut self) {
                    if let Some(s) = self.target.upgrade() {
                        let g = s.shared.gate.try_lock();
                        let st = s.shared.state.try_lock();
                        if g.is_ok() && st.is_ok() {
                            self.outside_ok.fetch_add(1, AtomicOrd::SeqCst);
                        }
                    }
                }
            }

            let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
            sched.shared.z_test.pre_lp1_dock.arm();
            let worker = sched.spawn_worker();
            assert!(
                sched
                    .shared
                    .z_test
                    .pre_lp1_dock
                    .wait_entered(Duration::from_secs(3)),
                "worker 须停在 pre-LP-1 无锁窗"
            );
            let outside_ok = Arc::new(AtomicUsize::new(0));
            let probe = LockCheckDrop {
                target: Arc::downgrade(&sched),
                outside_ok: Arc::clone(&outside_ok),
            };
            let h = sched
                .after(Duration::from_secs(60), move || drop(probe))
                .expect("注册成功");
            assert!(h.cancel(), "停靠窗内落地取消成墓碑");
            drop(h); // 主线程 Arc 先释放；堆内 Entry 持最后一份 TaskCell 强引用
            assert_eq!(outside_ok.load(AtomicOrd::SeqCst), 0, "尚未析构");
            sched.shared.z_test.pre_lp1_dock.release();
            // 墓碑 deadline 为 60s 远期：只有被 ④/PruneOne 主动摘除才会立即析构（不等 60s）。
            wait_until_z(
                "worker 在 Gate/State 双锁外析构该墓碑闭包",
                || outside_ok.load(AtomicOrd::SeqCst) == 1,
            );
            assert_eq!(sched.heap_len(), 0);
            assert!(sched.shared.check_gate_invariants());
            drop(worker);
            sched.close();
        }

        #[test]
        fn z_cancel_epoch_and_gate_generation_independent() {
            let sched = Scheduler::new(Arc::new(SystemClock));
            let h = sched
                .after(Duration::from_secs(60), || {})
                .expect("注册成功");
            let (ce0, g0) = (
                sched.shared.cancel_epoch.load(AtomicOrd::Relaxed),
                lock_gate(&sched.shared.gate).generation,
            );
            assert!(h.cancel(), "首次 cancel 赢 CAS");
            let (ce1, g1) = (
                sched.shared.cancel_epoch.load(AtomicOrd::Relaxed),
                lock_gate(&sched.shared.gate).generation,
            );
            assert_eq!(ce1, ce0 + 1, "cancel_epoch 独立 +1");
            assert_eq!(g1, g0 + 1, "Gate generation 站点 2 无条件 +1");
            assert!(!h.cancel(), "重复 cancel CAS 输家返 false");
            assert_eq!(sched.shared.cancel_epoch.load(AtomicOrd::Relaxed), ce1);
            assert_eq!(lock_gate(&sched.shared.gate).generation, g1);
            sched.close();
        }

        /// T-Z8b-L3 子集：FaultHook 三注入点 × 锁外/锁内（含 Gate mutex poison）
        /// 参数化——L3 先 P6′ 落账后原 payload 传播、不计 panic_count、名册无残留。
        fn run_l3_fault_case(site: u8, mode: u8, tag: &'static str) {
            let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
            let hold = cond_gate();
            let hold_guard = OpenOnDrop(Arc::clone(&hold));
            let mut workers = Vec::new();
            if site == 3 {
                // next_pending_deadline 故障钩位于 H2（backup 臂路径）：先让 A 忙、
                // B 当选 E1 backup 并进入 H1–H5，确保故障点被真实执行到。
                let entered = Arc::new(AtomicBool::new(false));
                let (e2, hg) = (Arc::clone(&entered), Arc::clone(&hold));
                sched
                    .after(Duration::ZERO, move || {
                        e2.store(true, AtomicOrd::SeqCst);
                        let mut b = hg.0.lock().unwrap_or_else(PoisonError::into_inner);
                        while !*b {
                            b = hg.1.wait(b).unwrap_or_else(PoisonError::into_inner);
                        }
                    })
                    .expect("占用任务注册成功")
                    .detach();
                workers.push(sched.spawn_worker());
                wait_until_z("owner A 忙", || entered.load(AtomicOrd::SeqCst));
            } else {
                sched
                    .after(Duration::from_secs(60), || {})
                    .expect("远锚注册成功")
                    .detach();
                workers.push(sched.spawn_worker());
            }
            workers.push(sched.spawn_worker());
            if site == 3 {
                wait_until_z("B 当选 backup 并进 H5", || {
                    sched.shared.backup_armed_count() == 1
                        && sched.shared.gate_backup_id().is_some()
                });
            } else {
                wait_until_z("双 worker 已进入名册", || {
                    sched.shared.gate_owner_id().is_some()
                        && (sched.shared.gate_waiter_len() >= 1
                            || sched.shared.backup_armed_count() == 1)
                });
            }
            let zt = &sched.shared.z_test;
            let p6_0 = zt.p6_exit_handoff_total.load(AtomicOrd::Relaxed);
            let l3_0 = zt.l3_enter_cnt.load(AtomicOrd::Relaxed);
            let panics0 = sched.panic_count();
            zt.arm_fault(site, mode);
            // 唤醒睡着的 worker 使其进入下一轮 loop-step 触发一次性注入。
            for w in &workers {
                unpark_node(&w.node);
            }

            let mut jhs = Vec::new();
            for w in &mut workers {
                jhs.push(w.thread.take().expect("未 join"));
            }
            let (tx, rx) = mpsc::channel();
            for (i, jh) in jhs.into_iter().enumerate() {
                let tx = tx.clone();
                thread::spawn(move || {
                    let _ = tx.send((i, jh.join()));
                });
            }
            drop(tx);

            // 只有一个一次性 fault ⇒ 先结束者必为被注入命中的 worker。
            let (dead_idx, dead_res) = rx
                .recv_timeout(Duration::from_secs(5))
                .expect("fault 注入 worker 必须有界终止");
            let payload = dead_res.expect_err("L3 必须原样传播 panic（Err）");
            assert_eq!(
                payload.downcast_ref::<&'static str>().copied(),
                Some(tag),
                "L3 payload 必须逐字等于注入 tag（禁替换）"
            );
            let dead_id = workers[dead_idx].node.id;

            // 不调 WorkerHandle::join（其内含 close 会洗名册）——直接读未关闸 Gate 快照。
            assert_eq!(
                zt.p6_exit_handoff_total.load(AtomicOrd::Relaxed),
                p6_0 + 1,
                "P6′ 交接在 join 返回前已落账恰 +1"
            );
            assert_eq!(zt.l3_enter_cnt.load(AtomicOrd::Relaxed), l3_0 + 1);
            assert_eq!(sched.panic_count(), panics0, "L3 不增 panic_count");
            assert!(zt.handoff_done_before_unwind.load(AtomicOrd::Relaxed));
            let snap = sched.shared.gate_snapshot_for_test();
            assert_ne!(
                snap.0,
                Some(dead_id),
                "owner 槽无死 id 残留（gate_snapshot_for_test）"
            );
            assert_ne!(snap.1, Some(dead_id), "backup 槽无死 id 残留");
            assert!(
                snap.2.iter().all(|&id| id != dead_id) && snap.3,
                "waiters 无死 id 残留且槽位齐整"
            );
            if site == 4 {
                assert!(
                    sched.shared.gate.is_poisoned(),
                    "site=4 真实在 Gate CS 内投毒"
                );
            } else if site == 1 && mode == 1 {
                assert!(
                    sched.shared.state.is_poisoned(),
                    "reclaim lock_held 真实在 State CS 内投毒"
                );
            } else if site == 3 && mode == 1 {
                assert!(
                    sched.shared.state.is_poisoned(),
                    "anchor lock_held 真实在 State CS 内投毒"
                );
            }
            assert!(sched.shared.check_gate_invariants());

            // 存活 worker 接管后继续可点火（先放占坑回调门，使被占住 owner 可返回领取）。
            open_gate(&hold);
            drop(hold_guard);
            let fired = Arc::new(AtomicU64::new(0));
            let f2 = Arc::clone(&fired);
            sched
                .after(Duration::ZERO, move || {
                    f2.fetch_add(1, AtomicOrd::SeqCst);
                })
                .expect("故障后调度器仍开放")
                .detach();
            wait_until_z("存活 worker 接管后点火新任务", || {
                fired.load(AtomicOrd::SeqCst) == 1
            });

            sched.close();
            let (_other_idx, other_res) = rx
                .recv_timeout(Duration::from_secs(5))
                .expect("另一 worker 在 close 广播后有界退出");
            other_res.expect("未注入 worker 正常 Ok 退出");
            // 若死的是 owner 或 A 曾被持住，close 后 worker 均会退出；raw join 兜底。
            for w in &mut workers {
                if let Some(t) = w.thread.take() {
                    t.join()
                        .expect("存活 worker 线程已回收（join 句柄已移走的跳过）");
                }
            }
            drop(workers);
        }

        #[test]
        fn z_l3_reclaim_lock_free_fault_handoffs_and_rethrows() {
            run_l3_fault_case(1, 0, "L3_FAULT_RECLAIM");
        }

        #[test]
        fn z_l3_reclaim_lock_held_state_poison_recovers_and_handoffs() {
            run_l3_fault_case(1, 1, "L3_FAULT_RECLAIM");
        }

        #[test]
        fn z_l3_next_pending_deadline_backup_fault_e3_recovers() {
            run_l3_fault_case(3, 0, "L3_FAULT_ANCHOR");
        }

        #[test]
        fn z_l3_gate_cs_fault_gate_poison_into_inner_recovers() {
            run_l3_fault_case(4, 1, "L3_FAULT_GATE");
        }

        /// h1_dock（e1 边）与 transfer_dock（交接后、callback 前）接线验证。
        #[test]
        fn z_docks_h1_and_transfer_observe_protocol_points() {
            let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
            let hold = cond_gate();
            let entered = Arc::new(AtomicBool::new(false));
            let (e2, hg) = (Arc::clone(&entered), Arc::clone(&hold));
            sched
                .after(Duration::ZERO, move || {
                    e2.store(true, AtomicOrd::SeqCst);
                    let mut b = hg.0.lock().unwrap_or_else(PoisonError::into_inner);
                    while !*b {
                        b = hg.1.wait(b).unwrap_or_else(PoisonError::into_inner);
                    }
                })
                .expect("A 占用任务注册成功")
                .detach();
            let mut workers = vec![sched.spawn_worker()];
            let _gate_guard = OpenOnDrop(Arc::clone(&hold));
            wait_until_z("A 为 owner 且持住 callback", || {
                entered.load(AtomicOrd::SeqCst) && sched.shared.gate_owner_id().is_some()
            });

            // h1_dock：B E1 初选快径跳 H1 进 H2–H5；被下一次外部 register unpark 后
            // 回 LP-1 → P2b④ → 完整 H1，在 e1 边停靠。
            workers.push(sched.spawn_worker());
            let b_node = Arc::clone(&workers[1].node);
            wait_until_z("B 当选 backup 并入 H5 睡", || {
                sched.shared.backup_armed_count() == 1
                    && sched.shared.gate_backup_id() == Some(b_node.id)
                    && b_node.park_state.load(AtomicOrd::Relaxed)
            });
            let h1 = &sched.shared.z_test.h1_dock;
            h1.arm();
            sched
                .after(Duration::from_secs(40), || {})
                .expect("触发站点 1 唤醒 backup 重入 H1")
                .detach();
            assert!(
                h1.wait_entered(Duration::from_secs(3)),
                "B 必须在 e1 H1 后停靠"
            );
            h1.release();
            assert!(sched.shared.check_gate_invariants());

            open_gate(&hold);
            // 等 A 跑完回 idle 后构造 transfer：保留 B 在 waiters 表，A 为 armed owner。
            drop(_gate_guard);
            join_raw_threads(&mut workers, &sched);

            // transfer_dock 独立精确验证：A armed owner + B 在 waiters，到期任务到来 ⇒
            // A 在 P3′④ pop B 移交 timer_owner 后停在 transfer_dock，T2 回调尚未执行。
            let sched2 = Arc::new(Scheduler::new(Arc::new(SystemClock)));
            sched2
                .after(Duration::from_secs(60), || {})
                .expect("远锚注册成功")
                .detach();
            let mut w2 = vec![sched2.spawn_worker(), sched2.spawn_worker()];
            // 等其中一人为 armed owner、另一人在 waiters 表。
            wait_until_z("一 armed owner 一在表 waiter", || {
                sched2.shared.gate_waiter_len() == 1
            });
            let owner_node = {
                let g = lock_gate(&sched2.shared.gate);
                Arc::clone(g.timer_owner.as_ref().expect("owner 在册"))
            };
            sched2.shared.z_test.transfer_dock.arm();
            let t2_ran = Arc::new(AtomicBool::new(false));
            let t2r = Arc::clone(&t2_ran);
            // 立即到期任务 ⇒ owner 醒后 P3′④ 先交接给 B 再执行 T2。
            sched2
                .after(Duration::ZERO, move || {
                    t2r.store(true, AtomicOrd::SeqCst);
                })
                .expect("T2 注册成功")
                .detach();
            assert!(
                sched2
                    .shared
                    .z_test
                    .transfer_dock
                    .wait_entered(Duration::from_secs(3)),
                "owner 必须在交接后、callback 前停在 transfer_dock"
            );
            assert_ne!(
                sched2.shared.gate_owner_id(),
                Some(owner_node.id),
                "停靠时 owner 身份已移交 waiter（交接先于 callback）"
            );
            assert!(
                !t2_ran.load(AtomicOrd::SeqCst),
                "停靠在 callback 前 ⇒ T2 尚未执行"
            );
            sched2.shared.z_test.transfer_dock.release();
            wait_until_z("放行后 T2 回调执行", || {
                t2_ran.load(AtomicOrd::SeqCst)
            });
            assert!(sched2.shared.check_gate_invariants());
            join_raw_threads(&mut w2, &sched2);
        }

        // ═══════════ Stage 2：正典 §8 全量规格测试批 ═══════════

        fn join_bounded(jh: JoinHandle<()>, timeout: Duration, what: &str) {
            let (tx, rx) = mpsc::channel();
            thread::spawn(move || {
                let _ = tx.send(jh.join());
            });
            match rx.recv_timeout(timeout) {
                Ok(Ok(())) => {}
                Ok(Err(e)) => panic!(
                    "{what}：worker 非预期 panic：{:?}",
                    e.downcast_ref::<&str>()
                ),
                Err(_) => panic!("{what}：有界 join 超时（工程测试阈值 {timeout:?}）"),
            }
        }

        fn close_and_join_bounded(workers: &mut [WorkerHandle], sched: &Scheduler) {
            sched.close();
            for h in workers.iter_mut() {
                if let Some(t) = h.thread.take() {
                    join_bounded(t, Duration::from_secs(4), "close 后 worker 退出");
                }
            }
        }

        fn block_on_gate(g: &Arc<(Mutex<bool>, Condvar)>) {
            let mut b = g.0.lock().unwrap_or_else(PoisonError::into_inner);
            while !*b {
                b = g.1.wait(b).unwrap_or_else(PoisonError::into_inner);
            }
        }

        mod z_t_spec {
            use super::*;

            /// T-Z1：owner parked@60s 旧锚；注册 D=now+100ms ⇒ 在 [D, D+2s] 点火且远早于旧锚。
            #[test]
            fn t_z1_owner_parked_far_early_d_fires() {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                sched
                    .after(Duration::from_secs(60), || {})
                    .unwrap()
                    .detach();
                let mut w = vec![sched.spawn_worker()];
                wait_until_z("owner armed@60s", || {
                    sched.shared.gate_snapshot_for_test().4
                });
                let t_reg = sched.shared.clock.now_instant();
                let fire_at = Arc::new(Mutex::new(None));
                let fa2 = Arc::clone(&fire_at);
                sched
                    .after(Duration::from_millis(100), move || {
                        *fa2.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
                    })
                    .unwrap()
                    .detach();
                wait_until_z("D 在 SLO 内点火", || {
                    fire_at
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .is_some()
                });
                let f = fire_at
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .unwrap();
                assert!(
                    f >= t_reg + Duration::from_millis(100),
                    "不得早于 deadline D"
                );
                assert!(f <= t_reg + Duration::from_millis(2100), "D+2s 工程阈值内");
                assert!(f < t_reg + Duration::from_secs(5), "不晚于旧锚 60s");
                close_and_join_bounded(&mut w, &sched);
            }

            /// T-Z3：transfer_dock 停交接后窗；并发 stop(新 owner) 与 register ⇒
            /// 恰一 owner、被 stop 者不在 owner/waiters、全部线程有界 exit。
            #[test]
            fn t_z3_owner_transfer_racing_stop_and_register() {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                sched
                    .after(Duration::from_secs(60), || {})
                    .unwrap()
                    .detach();
                let mut w = vec![
                    sched.spawn_worker(),
                    sched.spawn_worker(),
                    sched.spawn_worker(),
                ];
                wait_until_z("一 owner 二 waiter", || {
                    sched.shared.gate_waiter_len() == 2 && sched.shared.gate_owner_id().is_some()
                });
                sched.shared.z_test.transfer_dock.arm();
                sched.after(Duration::ZERO, || {}).unwrap().detach();
                assert!(
                    sched
                        .shared
                        .z_test
                        .transfer_dock
                        .wait_entered(Duration::from_secs(3))
                );
                let (cur_owner, _, _waiters, slots_ok, _) = sched.shared.gate_snapshot_for_test();
                assert!(slots_ok);
                let cur_owner = cur_owner.expect("交接后已有新 owner");
                let v_node = w
                    .iter()
                    .find(|h| h.node.id == cur_owner)
                    .map(|h| Arc::clone(&h.node))
                    .expect("新 owner 属本组 worker");
                let v_id = v_node.id;

                let s2 = Arc::clone(&sched);
                let vn2 = Arc::clone(&v_node);
                let t_stop = thread::spawn(move || stop_worker_node(&s2.shared, &vn2));
                let s3 = Arc::clone(&sched);
                let t_reg = thread::spawn(move || {
                    s3.after(Duration::from_millis(30), || {}).unwrap().detach();
                });
                sched.shared.z_test.transfer_dock.release();
                t_stop.join().unwrap();
                t_reg.join().unwrap();

                wait_until_z(
                    "被 stop 的新 owner 退出且后继 owner 唯一且不在表",
                    || {
                        let (o, _, ws_ids, ok, _) = sched.shared.gate_snapshot_for_test();
                        match o {
                            Some(oid) => {
                                v_node.role() == Role::Exited
                                    && oid != v_id
                                    && ok
                                    && !ws_ids.contains(&oid)
                                    && !ws_ids.contains(&v_id)
                            }
                            None => false,
                        }
                    },
                );
                assert_eq!(v_node.wait_slot.load(AtomicOrd::Relaxed), SLOT_NONE);
                assert!(sched.shared.check_gate_invariants());
                // 全部剩余 worker 也能在 close 后有界退出（无 waiter 遗失/死线程卡名册）。
                close_and_join_bounded(&mut w, &sched);
            }

            /// T-Z4：owner callback（callback_gate）持住期间 timer_owner 已交接 ≠ 旧 owner；
            /// 新 owner 臂期间早锚事件被新 owner 吸收并在工程阈值内点火。
            #[test]
            fn t_z4_handoff_before_callback_new_owner_absorbs_anchor() {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                sched
                    .after(Duration::from_secs(60), || {})
                    .unwrap()
                    .detach();
                let mut w = vec![sched.spawn_worker()];
                wait_until_z("A armed owner", || sched.shared.gate_snapshot_for_test().4);
                let a_id = sched.shared.gate_owner_id().unwrap();
                w.push(sched.spawn_worker());
                wait_until_z("B 在 waiters 表内", || {
                    sched.shared.gate_waiter_len() == 1
                });

                let cb_gate = cond_gate();
                let cb_guard = OpenOnDrop(Arc::clone(&cb_gate));
                let t1_entered = Arc::new(AtomicBool::new(false));
                let (te2, cg2) = (Arc::clone(&t1_entered), Arc::clone(&cb_gate));
                sched
                    .after(Duration::ZERO, move || {
                        te2.store(true, AtomicOrd::SeqCst);
                        block_on_gate(&cg2);
                    })
                    .unwrap()
                    .detach();
                wait_until_z("A 领取 T1 进 callback 持住", || {
                    t1_entered.load(AtomicOrd::SeqCst)
                });
                let new_owner = sched.shared.gate_owner_id().expect("owner 已交接给 B");
                assert_ne!(
                    new_owner, a_id,
                    "callback 持住期间 timer_owner ≠ 旧 owner A"
                );
                assert!(sched.shared.check_gate_invariants());

                let d_fired = Arc::new(AtomicU64::new(0));
                let df2 = Arc::clone(&d_fired);
                sched
                    .after(Duration::from_millis(40), move || {
                        df2.fetch_add(1, AtomicOrd::SeqCst);
                    })
                    .unwrap()
                    .detach();
                wait_until_z(
                    "新 owner 臂期间吸收早锚并点火 D（A 仍持 callback）",
                    || d_fired.load(AtomicOrd::SeqCst) == 1,
                );
                assert_eq!(
                    sched.shared.gate_owner_id(),
                    Some(new_owner),
                    "owner 身份保持 B"
                );
                open_gate(&cb_gate);
                drop(cb_guard);
                close_and_join_bounded(&mut w, &sched);
            }

            /// T-Z5：N=4 ready + M=3 waiters（共 4 worker）⇒ 并行链同时进入 4 个回调、
            /// 执行线程 ≤ 4（1 owner + 3 handoff 执行者），链在排空后终止且空闲零自旋。
            #[test]
            fn t_z5_parallel_handoff_chain_and_termination() {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                let bar = cond_gate();
                let bar_guard = OpenOnDrop(Arc::clone(&bar));
                let entered = Arc::new(AtomicUsize::new(0));
                let completed = Arc::new(AtomicUsize::new(0));
                let threads = Arc::new(Mutex::new(std::collections::HashSet::new()));
                for _ in 0..4 {
                    let (en2, co2, th2, bg2) = (
                        Arc::clone(&entered),
                        Arc::clone(&completed),
                        Arc::clone(&threads),
                        Arc::clone(&bar),
                    );
                    sched
                        .after(Duration::ZERO, move || {
                            en2.fetch_add(1, AtomicOrd::SeqCst);
                            th2.lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .insert(thread::current().id());
                            block_on_gate(&bg2);
                            co2.fetch_add(1, AtomicOrd::SeqCst);
                        })
                        .unwrap()
                        .detach();
                }
                let mut w = vec![
                    sched.spawn_worker(),
                    sched.spawn_worker(),
                    sched.spawn_worker(),
                    sched.spawn_worker(),
                ];
                let all_in =
                    wait_until_z_ok("4 任务全部并行进入（非单线程串行）", || {
                        entered.load(AtomicOrd::SeqCst) == 4
                    });
                open_gate(&bar);
                drop(bar_guard);
                assert!(
                    all_in,
                    "4 个 ready 任务未在 SLO 内并行进入（交接链断裂/串行退化）"
                );
                wait_until_z("全部回调完成", || {
                    completed.load(AtomicOrd::SeqCst) == 4
                });
                assert!(
                    threads.lock().unwrap_or_else(PoisonError::into_inner).len() <= 4,
                    "执行者线程数 ≤ worker 数 4"
                );
                assert_eq!(sched.heap_len(), 0);
                assert!(sched.shared.check_gate_invariants());
                // 链在无 ready 后终止：空堆无限 park 下圈数在窗内零增长。
                thread::sleep(ms(40));
                let p0 = sched.worker_passes();
                thread::sleep(ms(60));
                assert_eq!(
                    sched.worker_passes(),
                    p0,
                    "排空后 owner 重锚/park 静止无链空转"
                );
                close_and_join_bounded(&mut w, &sched);
            }

            /// T-Z6：stop(owner parked) ⇒ owner 定向醒并退出，B/C 恰一成为新 owner。
            #[test]
            fn t_z6_stop_owner_targeted_and_successor() {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                let hold = cond_gate();
                let hold_guard = OpenOnDrop(Arc::clone(&hold));
                let entered = Arc::new(AtomicBool::new(false));
                let cb_done = Arc::new(AtomicBool::new(false));
                let (e2, d2, hg) = (
                    Arc::clone(&entered),
                    Arc::clone(&cb_done),
                    Arc::clone(&hold),
                );
                sched
                    .after(Duration::ZERO, move || {
                        e2.store(true, AtomicOrd::SeqCst);
                        block_on_gate(&hg);
                        d2.store(true, AtomicOrd::SeqCst);
                    })
                    .unwrap()
                    .detach();
                let mut w = vec![sched.spawn_worker()];
                wait_until_z("owner A 持住 callback", || {
                    entered.load(AtomicOrd::SeqCst)
                });
                let owner_id = sched.shared.gate_owner_id().unwrap();
                w.push(sched.spawn_worker());
                w.push(sched.spawn_worker());
                wait_until_z("B/C 两名 waiter 在表且 backup 已定", || {
                    sched.shared.gate_waiter_len() == 2 && sched.shared.backup_armed_count() == 1
                });
                let owner_node = w
                    .iter()
                    .find(|h| h.node.id == owner_id)
                    .map(|h| Arc::clone(&h.node))
                    .unwrap();
                let other_unparks0: Vec<usize> = w
                    .iter()
                    .filter(|h| h.node.id != owner_id)
                    .map(|h| h.node.unpark_count.load(AtomicOrd::Relaxed))
                    .collect();
                stop_worker_node(&sched.shared, &owner_node);
                assert!(
                    !cb_done.load(AtomicOrd::SeqCst),
                    "读窗内 owner 未离开 callback（未进 P6′）"
                );
                let other_unparks1: Vec<usize> = w
                    .iter()
                    .filter(|h| h.node.id != owner_id)
                    .map(|h| h.node.unpark_count.load(AtomicOrd::Relaxed))
                    .collect();
                assert_eq!(
                    other_unparks0, other_unparks1,
                    "P4′ 同步段不 unpark 无关 worker"
                );
                open_gate(&hold);
                drop(hold_guard);
                wait_until_z("owner 退出且 B 或 C 恰一接管", || {
                    let (o, _, wids, ok, _) = sched.shared.gate_snapshot_for_test();
                    owner_node.role() == Role::Exited
                        && o.is_some_and(|id| id != owner_id && wids.iter().all(|&x| x != id))
                        && ok
                });
                assert!(sched.shared.check_gate_invariants());
                close_and_join_bounded(&mut w, &sched);
            }

            /// T-Z7：stop(队列中 waiter W) ⇒ 同步摘除槽位 len−1、被移节点槽位修正（INV-SLOT）、W 退出。
            #[test]
            fn t_z7_stop_waiter_slot_compaction() {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                sched
                    .after(Duration::from_secs(60), || {})
                    .unwrap()
                    .detach();
                let mut w = vec![
                    sched.spawn_worker(),
                    sched.spawn_worker(),
                    sched.spawn_worker(),
                    sched.spawn_worker(),
                ];
                wait_until_z("一 armed owner 三 plain waiter", || {
                    sched.shared.gate_waiter_len() == 3 && sched.shared.gate_snapshot_for_test().4
                });
                let target_node = {
                    let g = lock_gate(&sched.shared.gate);
                    let n = g.waiters.get(1).expect("表内下标 1 存在");
                    assert_eq!(slot_of(n), Some(1));
                    Arc::clone(n)
                };
                stop_worker_node(&sched.shared, &target_node);
                assert_eq!(sched.shared.gate_waiter_len(), 2, "P4′ 同步摘槽 len−1");
                assert_eq!(target_node.wait_slot.load(AtomicOrd::Relaxed), SLOT_NONE);
                assert!(
                    sched.shared.check_gate_invariants(),
                    "INV-SLOT 反向索引已修正"
                );
                wait_until_z("被 stop waiter 正常退出", || {
                    target_node.role() == Role::Exited
                });
                assert_eq!(sched.shared.gate_waiter_len(), 2);
                assert!(sched.shared.check_gate_invariants());
                close_and_join_bounded(&mut w, &sched);
            }

            /// T-Z8：exit_dock 停退出收尾；并发 register(早锚) 与 close 两轮交错，无观测真空。
            #[test]
            fn t_z8_owner_exit_race_register_and_close() {
                for round in 0..2 {
                    let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                    sched
                        .after(Duration::from_secs(60), || {})
                        .unwrap()
                        .detach();
                    let mut w = vec![sched.spawn_worker(), sched.spawn_worker()];
                    wait_until_z("owner + 1 waiter 在册", || {
                        sched.shared.gate_owner_id().is_some()
                            && sched.shared.gate_waiter_len() == 1
                    });
                    let owner_id = sched.shared.gate_owner_id().unwrap();
                    sched.shared.z_test.exit_dock.arm();
                    if round == 0 {
                        // 轮 1：stop 死前交接后停 exit_dock ⇒ 继任已落位，早锚由继任点火。
                        let on = w
                            .iter()
                            .find(|h| h.node.id == owner_id)
                            .map(|h| Arc::clone(&h.node))
                            .unwrap();
                        stop_worker_node(&sched.shared, &on);
                        assert!(
                            sched
                                .shared
                                .z_test
                                .exit_dock
                                .wait_entered(Duration::from_secs(3))
                        );
                        assert!(
                            sched
                                .shared
                                .gate_owner_id()
                                .is_some_and(|id| id != owner_id),
                            "P6′② 余表非空时必须同 CS 任命继任者（非 None）"
                        );
                        let fired = Arc::new(AtomicU64::new(0));
                        let f2 = Arc::clone(&fired);
                        sched
                            .after(Duration::ZERO, move || {
                                f2.fetch_add(1, AtomicOrd::SeqCst);
                            })
                            .unwrap()
                            .detach();
                        sched.shared.z_test.exit_dock.release();
                        wait_until_z("继任者在工程阈值内点火早锚", || {
                            fired.load(AtomicOrd::SeqCst) == 1
                        });
                    } else {
                        let s2 = Arc::clone(&sched);
                        let closer = thread::spawn(move || s2.close());
                        let fired = Arc::new(AtomicU64::new(0));
                        sched
                            .after(Duration::ZERO, move || {
                                fired.fetch_add(1, AtomicOrd::SeqCst);
                            })
                            .ok();
                        sched.shared.z_test.exit_dock.release();
                        closer.join().expect("close 有界完成");
                        assert!(sched.is_closed());
                        sched.shared.z_test.exit_dock.release();
                    }
                    close_and_join_bounded(&mut w, &sched);
                    assert!(sched.shared.check_gate_invariants());
                }
            }

            /// T-Z9：owner parked + 3 waiters + 1 外部在途回调（cb_gate 持住）⇒ close
            /// 有界返回不等在途，全部 parked worker 早醒并退出，句柄侧全 Cancelled。
            #[test]
            fn t_z9_close_broadcast_with_inflight_callback() {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                let cb_gate = cond_gate();
                let cb_guard = OpenOnDrop(Arc::clone(&cb_gate));
                let inflight_entered = Arc::new(AtomicBool::new(false));
                let (ie2, cg2) = (Arc::clone(&inflight_entered), Arc::clone(&cb_gate));
                sched
                    .after(Duration::ZERO, move || {
                        ie2.store(true, AtomicOrd::SeqCst);
                        block_on_gate(&cg2);
                    })
                    .unwrap()
                    .detach();
                let s_tick = Arc::clone(&sched);
                let t_cb = thread::spawn(move || {
                    s_tick.tick();
                });
                wait_until_z("外部回调在途持住", || {
                    inflight_entered.load(AtomicOrd::SeqCst)
                });

                sched
                    .after(Duration::from_secs(60), || {})
                    .unwrap()
                    .detach();
                let h_pending = sched.after(Duration::from_secs(120), || {}).unwrap();
                let mut w = vec![
                    sched.spawn_worker(),
                    sched.spawn_worker(),
                    sched.spawn_worker(),
                    sched.spawn_worker(),
                ];
                wait_until_z("owner parked + 恰 3 waiters", || {
                    sched.shared.gate_waiter_len() == 3 && sched.shared.gate_snapshot_for_test().4
                });
                let t0 = Instant::now();
                sched.close();
                assert!(
                    t0.elapsed() < Duration::from_millis(500),
                    "close 不等在途回调有界返回"
                );
                for h in w.iter_mut() {
                    if let Some(t) = h.thread.take() {
                        join_bounded(t, Duration::from_secs(2), "T-Z9 parked worker 全醒退出");
                    }
                }
                assert!(
                    !h_pending.cancel(),
                    "句柄侧 pending 任务已被 close 标 Cancelled（幂等 cancel 返 false）"
                );
                assert_eq!(
                    sched.live_registrations(),
                    1,
                    "在途条目未在堆内，额度待其回调退役释放（G29-D3）"
                );
                assert!(sched.shared.check_gate_invariants());
                open_gate(&cb_gate);
                drop(cb_guard);
                t_cb.join().expect("在途回调放行后正常收尾");
                assert_eq!(
                    sched.live_registrations(),
                    0,
                    "在途回调退役后 #58 额度恰好一次回收至 0"
                );
                drop(w);
            }

            /// T-Z10：live W=2，累计 spawn/drop 1000 次 ⇒ 全程 waiters.len ≤ 2、名册
            /// INV 不破，终态无残留（驻留不随累计 churn 增长）。
            #[test]
            fn t_z10_churn_1000_spawn_exit_residency() {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                let mut base = [sched.spawn_worker(), sched.spawn_worker()];
                wait_until_z("2 常驻 worker 落位（1 owner + ≤1 waiter）", || {
                    sched.shared.gate_owner_id().is_some() && sched.shared.gate_waiter_len() <= 1
                });
                let mut max_waiters = sched.shared.gate_waiter_len();
                let mut invariant_ok = true;
                for _ in 0..1000 {
                    let t = sched.spawn_worker();
                    drop(t); // P4′ stop，线程随后自退
                    let wl = sched.shared.gate_waiter_len();
                    if wl > max_waiters {
                        max_waiters = wl;
                    }
                    if wl > 2 || !sched.shared.check_gate_invariants() {
                        invariant_ok = false;
                    }
                }
                assert!(
                    invariant_ok,
                    "churn 全程 INV-SLOT/INV-BACKUP 成立且 waiters.len ≤ 2"
                );
                assert!(max_waiters <= 2, "驻留峰值 ≤ 2（实际 max={max_waiters}）");
                close_and_join_bounded(&mut base, &sched);
                let (_, b, wids, ok, _) = sched.shared.gate_snapshot_for_test();
                assert!(b.is_none() && wids.is_empty() && ok, "终态名册无残留");
            }

            /// T-Z11（mid-flight PM 缺口）：A callback 持住 → B 领 T2 持住 → T3 DUE 注入 →
            /// A 返回进 idle ⇒ T3 在 A 的 idle 检查窗内被 A 领取执行，A 未入 waiters，不等 B 返回。
            #[test]
            fn t_z11_mid_flight_a_idle_claims_t3_not_waiters() {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                let ga = cond_gate();
                let gb = cond_gate();
                let ga_guard = OpenOnDrop(Arc::clone(&ga));
                let gb_guard = OpenOnDrop(Arc::clone(&gb));
                let ea = Arc::new(AtomicBool::new(false));
                let eb = Arc::new(AtomicBool::new(false));
                let (ea2, ga2) = (Arc::clone(&ea), Arc::clone(&ga));
                sched
                    .after(Duration::ZERO, move || {
                        ea2.store(true, AtomicOrd::SeqCst);
                        block_on_gate(&ga2);
                    })
                    .unwrap()
                    .detach();
                let mut w = vec![sched.spawn_worker()];
                wait_until_z("A owner 忙持 T1", || {
                    ea.load(AtomicOrd::SeqCst) && sched.shared.gate_owner_id().is_some()
                });
                let a_id = sched.shared.gate_owner_id().unwrap();
                w.push(sched.spawn_worker());
                // 等 B 成为 backup（在 waiters 内）。
                wait_until_z("B 成为 backup", || {
                    sched.shared.gate_backup_id().is_some_and(|id| id != a_id)
                });
                let (eb2, gb2) = (Arc::clone(&eb), Arc::clone(&gb));
                sched
                    .after(Duration::ZERO, move || {
                        eb2.store(true, AtomicOrd::SeqCst);
                        block_on_gate(&gb2);
                    })
                    .unwrap()
                    .detach();
                wait_until_z(
                    "B 领 T2 持住（P2b④ 清 backup 后以普通 worker 跑）",
                    || eb.load(AtomicOrd::SeqCst) && sched.shared.gate_backup_id().is_none(),
                );

                let t3_fired = Arc::new(AtomicU64::new(0));
                let tf2 = Arc::clone(&t3_fired);
                sched
                    .after(Duration::ZERO, move || {
                        tf2.fetch_add(1, AtomicOrd::SeqCst);
                    })
                    .unwrap()
                    .detach();
                assert_eq!(
                    t3_fired.load(AtomicOrd::SeqCst),
                    0,
                    "T3 注入时 A/B 均持住尚未火"
                );
                open_gate(&ga); // 仅放 A，不放 B
                drop(ga_guard);
                wait_until_z(
                    "T3 在 A 的 idle ④ 检查窗内被 A 领取点火（不等 B 返回）",
                    || t3_fired.load(AtomicOrd::SeqCst) == 1,
                );
                assert!(eb.load(AtomicOrd::SeqCst), "B 仍持 T2 未完成");
                assert!(
                    w.iter()
                        .all(|h| slot_of(&h.node).is_none() || h.node.id != a_id)
                );
                assert!(
                    !sched.shared.gate_snapshot_for_test().2.contains(&a_id),
                    "A 未进入 waiters"
                );
                open_gate(&gb);
                drop(gb_guard);
                close_and_join_bounded(&mut w, &sched);
            }

            /// T-Z12：callback 返回后旧锚 d_far=60s 不沿用 ⇒ 回调期间注 D=+300ms 重采样按期点火。
            #[test]
            fn t_z12_owner_callback_return_resamples_anchor() {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                sched
                    .after(Duration::from_secs(60), || {})
                    .unwrap()
                    .detach(); // 旧锚 d_far ≈ 60s 留堆
                let hold = cond_gate();
                let hold_guard = OpenOnDrop(Arc::clone(&hold));
                let entered = Arc::new(AtomicBool::new(false));
                let (e2, hg) = (Arc::clone(&entered), Arc::clone(&hold));
                sched
                    .after(Duration::ZERO, move || {
                        e2.store(true, AtomicOrd::SeqCst);
                        block_on_gate(&hg);
                    })
                    .unwrap()
                    .detach();
                let mut w = vec![sched.spawn_worker()];
                wait_until_z("唯一 worker 领 T1（waiters=∅）持住", || {
                    entered.load(AtomicOrd::SeqCst) && sched.shared.gate_waiter_len() == 0
                });
                let t_dreg = sched.shared.clock.now_instant();
                let fire_at = Arc::new(Mutex::new(None));
                let fa2 = Arc::clone(&fire_at);
                sched
                    .after(Duration::from_millis(300), move || {
                        *fa2.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
                    })
                    .unwrap()
                    .detach();
                thread::sleep(ms(50));
                assert!(
                    fire_at
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .is_none()
                );
                open_gate(&hold);
                drop(hold_guard);
                wait_until_z("D 在重采样后 [D, D+2s] 内点火", || {
                    fire_at
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .is_some()
                });
                let f = fire_at
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .unwrap();
                assert!(
                    f >= t_dreg + Duration::from_millis(300),
                    "D 不早于 deadline"
                );
                assert!(
                    f <= t_dreg + Duration::from_millis(2300),
                    "D 在 D+2s SLO 内"
                );
                assert!(f < t_dreg + Duration::from_secs(5), "未沿用旧锚 60s");
                close_and_join_bounded(&mut w, &sched);
            }

            /// T-ZB1：owner callback 期间到期 ⇒ backup 臂至 d_b 并 P2b④ 领取（owner 身份不动）。
            #[test]
            fn t_zb1_owner_busy_backup_claims_at_deadline() {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                let hold = cond_gate();
                let hold_guard = OpenOnDrop(Arc::clone(&hold));
                let entered = Arc::new(AtomicBool::new(false));
                let (e2, hg) = (Arc::clone(&entered), Arc::clone(&hold));
                sched
                    .after(Duration::ZERO, move || {
                        e2.store(true, AtomicOrd::SeqCst);
                        block_on_gate(&hg);
                    })
                    .unwrap()
                    .detach();
                let mut w = vec![sched.spawn_worker()];
                wait_until_z("owner A 忙", || entered.load(AtomicOrd::SeqCst));
                let a_id = sched.shared.gate_owner_id().unwrap();
                sched
                    .after(Duration::from_secs(60), || {})
                    .unwrap()
                    .detach();
                w.push(sched.spawn_worker());
                wait_until_z("backup 当选并武装", || {
                    sched.shared.backup_armed_count() == 1
                });

                let t_reg = sched.shared.clock.now_instant();
                let fire_at = Arc::new(Mutex::new(None));
                let fa2 = Arc::clone(&fire_at);
                sched
                    .after(Duration::from_millis(150), move || {
                        *fa2.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
                    })
                    .unwrap()
                    .detach();
                wait_until_z(
                    "backup 在 d_b 到期重检后领取点火（owner 仍忙）",
                    || {
                        fire_at
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .is_some()
                    },
                );
                let f = fire_at
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .unwrap();
                assert!(f >= t_reg + Duration::from_millis(150));
                assert!(f <= t_reg + Duration::from_millis(2150));
                assert_eq!(
                    sched.shared.gate_owner_id(),
                    Some(a_id),
                    "INV-OWNER：backup 领取不改 owner"
                );
                assert!(sched.shared.backup_armed_count() <= 1);
                assert!(sched.shared.check_gate_invariants());
                open_gate(&hold);
                drop(hold_guard);
                close_and_join_bounded(&mut w, &sched);
            }

            /// T-ZB3：backup 移除即席重选后竞争领取仍 exactly-once、无幽灵账。
            #[test]
            fn t_zb3_e3_reelect_then_contention_claim_exactly_once() {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                let hold = cond_gate();
                let hold_guard = OpenOnDrop(Arc::clone(&hold));
                let entered = Arc::new(AtomicBool::new(false));
                let (e2, hg) = (Arc::clone(&entered), Arc::clone(&hold));
                sched
                    .after(Duration::ZERO, move || {
                        e2.store(true, AtomicOrd::SeqCst);
                        block_on_gate(&hg);
                    })
                    .unwrap()
                    .detach();
                let mut w = vec![sched.spawn_worker()];
                wait_until_z("A 忙", || entered.load(AtomicOrd::SeqCst));
                w.push(sched.spawn_worker());
                w.push(sched.spawn_worker());
                wait_until_z("2 waiter 在表且 1 backup", || {
                    sched.shared.gate_waiter_len() == 2 && sched.shared.backup_armed_count() == 1
                });
                let old_b = sched.shared.gate_backup_id().unwrap();
                let idx = w.iter().position(|h| h.node.id == old_b).unwrap();
                let victim = w.remove(idx);
                drop(victim); // P4′ stop ⇒ E3 重选
                wait_until_z("E3 提升另一 waiter 为新 backup", || {
                    sched.shared.gate_backup_id().is_some_and(|id| id != old_b)
                        && sched.shared.gate_waiter_len() == 1
                });
                let fired = Arc::new(AtomicU64::new(0));
                let f2 = Arc::clone(&fired);
                sched
                    .after(Duration::from_millis(60), move || {
                        f2.fetch_add(1, AtomicOrd::SeqCst);
                    })
                    .unwrap()
                    .detach();
                wait_until_z("新 backup 到期领取任务", || {
                    fired.load(AtomicOrd::SeqCst) >= 1
                });
                thread::sleep(ms(80));
                assert_eq!(fired.load(AtomicOrd::SeqCst), 1, "竞争领取 exactly-once");
                assert!(sched.shared.backup_armed_count() <= 1);
                assert!(sched.shared.check_gate_invariants());
                open_gate(&hold);
                drop(hold_guard);
                close_and_join_bounded(&mut w, &sched);
            }

            /// T-ZB4：owner busy + backup B + 余 waiter C；B 框架步 panic ⇒ P6′ E3 先重选 C
            /// 再 resume_unwind，C 接管后早锚 D 在 A 仍忙时点火（u0-u6 顺序承接）。
            #[test]
            fn t_zb4_backup_panic_reelects_c_before_propagate() {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                let hold = cond_gate();
                let hold_guard = OpenOnDrop(Arc::clone(&hold));
                let entered = Arc::new(AtomicBool::new(false));
                let (e2, hg) = (Arc::clone(&entered), Arc::clone(&hold));
                sched
                    .after(Duration::ZERO, move || {
                        e2.store(true, AtomicOrd::SeqCst);
                        block_on_gate(&hg);
                    })
                    .unwrap()
                    .detach();
                let mut w = vec![sched.spawn_worker()];
                wait_until_z("A owner 忙", || entered.load(AtomicOrd::SeqCst));
                w.push(sched.spawn_worker());
                w.push(sched.spawn_worker());
                wait_until_z("B=backup、C 在表 plain", || {
                    sched.shared.backup_armed_count() == 1 && sched.shared.gate_waiter_len() == 2
                });
                let b_id = sched.shared.gate_backup_id().unwrap();
                let b_idx = w.iter().position(|h| h.node.id == b_id).unwrap();
                let b_jh = w[b_idx].thread.take().unwrap();
                let c_id = {
                    let g = lock_gate(&sched.shared.gate);
                    g.waiters
                        .iter()
                        .map(|n| n.id)
                        .find(|&id| id != b_id)
                        .expect("余表另一 waiter C")
                };
                let (tx, rx) = mpsc::channel();
                thread::spawn(move || {
                    let _ = tx.send(b_jh.join());
                });

                let l3_0 = sched.shared.z_test.l3_enter_cnt.load(AtomicOrd::Relaxed);
                sched.shared.z_test.arm_fault(2, 0); // clock_sample 锁外注入
                // 唤醒 backup 触发 L3。
                {
                    let g = lock_gate(&sched.shared.gate);
                    for n in &g.waiters {
                        if n.id == b_id {
                            unpark_node(n);
                        }
                    }
                }
                let res = rx
                    .recv_timeout(Duration::from_secs(4))
                    .expect("B 有界 panic 终止（join 句柄被外部 join 线程回收）");
                let payload = res.expect_err("B 的 join 必须返回 Err");
                assert_eq!(
                    payload.downcast_ref::<&'static str>().copied(),
                    Some("L3_FAULT_CLOCK")
                );
                assert!(sched.shared.z_test.l3_enter_cnt.load(AtomicOrd::Relaxed) > l3_0);
                assert_eq!(sched.panic_count(), 0);
                assert_ne!(
                    sched.shared.gate_backup_id(),
                    Some(b_id),
                    "backup 幽灵槽已清"
                );
                assert_eq!(
                    sched.shared.gate_backup_id(),
                    Some(c_id),
                    "P6′③ E3 必须在 resume_unwind 前重选余表唯一的 C"
                );

                // 残余在表 C 承接：owner 仍忙时注入早锚 D ⇒ 新 backup 醒后领取点火。
                let d_fired = Arc::new(AtomicU64::new(0));
                let df2 = Arc::clone(&d_fired);
                sched
                    .after(Duration::from_millis(50), move || {
                        df2.fetch_add(1, AtomicOrd::SeqCst);
                    })
                    .unwrap()
                    .detach();
                wait_until_z("E3 承接 backup 在 owner 忙时点火 D", || {
                    d_fired.load(AtomicOrd::SeqCst) == 1
                });
                assert!(sched.shared.check_gate_invariants());
                open_gate(&hold);
                drop(hold_guard);
                close_and_join_bounded(&mut w, &sched);
            }

            /// T-ZB5（引理 D-传播）：owner 忙、backup 睡旧远锚 60s ⇒ register 早锚 D'=now+150ms
            /// 的双醒 backup 路送达 ⇒ B token 醒重采 d_b（H2 新读、arm_gen 前进）并在 D' 领取。
            #[test]
            fn t_zb5_backup_anchor_propagation_on_early_register() {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                let hold = cond_gate();
                let hold_guard = OpenOnDrop(Arc::clone(&hold));
                let entered = Arc::new(AtomicBool::new(false));
                let (e2, hg) = (Arc::clone(&entered), Arc::clone(&hold));
                sched
                    .after(Duration::ZERO, move || {
                        e2.store(true, AtomicOrd::SeqCst);
                        block_on_gate(&hg);
                    })
                    .unwrap()
                    .detach();
                let mut w = vec![sched.spawn_worker()];
                wait_until_z("A 忙", || entered.load(AtomicOrd::SeqCst));
                sched
                    .after(Duration::from_secs(60), || {})
                    .unwrap()
                    .detach(); // 旧锚 60s
                w.push(sched.spawn_worker());
                wait_until_z("B 当选 backup 睡远锚", || {
                    sched.shared.gate_backup_id().is_some()
                        && !sched.shared.gate_snapshot_for_test().4
                        && w[1].node.park_state.load(AtomicOrd::Relaxed)
                });
                thread::sleep(ms(30));
                let arm_gen0 = sched.shared.z_test.backup_arm_gen.load(AtomicOrd::Relaxed);
                let h2_0 = sched
                    .shared
                    .z_test
                    .h2_state_read_seq
                    .load(AtomicOrd::Relaxed);
                let up0 = w[1].node.unpark_count.load(AtomicOrd::Relaxed);

                let t_reg = sched.shared.clock.now_instant();
                let fired = Arc::new(AtomicU64::new(0));
                let f2 = Arc::clone(&fired);
                sched
                    .after(Duration::from_millis(150), move || {
                        f2.fetch_add(1, AtomicOrd::SeqCst);
                    })
                    .unwrap()
                    .detach();
                // 先验证锚传播（B 重读 H2 且收到 unpark、arm_gen 前进），再等 D' 点火。
                wait_until_z(
                    "backup 锚变化 token 醒且重读 H2/arm_gen 更新",
                    || {
                        w[1].node.unpark_count.load(AtomicOrd::Relaxed) > up0
                            && sched
                                .shared
                                .z_test
                                .h2_state_read_seq
                                .load(AtomicOrd::Relaxed)
                                > h2_0
                            && sched.shared.z_test.backup_arm_gen.load(AtomicOrd::Relaxed)
                                > arm_gen0
                    },
                );
                wait_until_z(
                    "D' 在新臂到期时由 backup 领取点火（owner 仍忙）",
                    || fired.load(AtomicOrd::SeqCst) == 1,
                );
                let elapsed_ok = t_reg.elapsed() <= Duration::from_millis(2150);
                assert!(elapsed_ok, "D' 在工程阈值内点火");
                assert!(sched.shared.check_gate_invariants());
                open_gate(&hold);
                drop(hold_guard);
                close_and_join_bounded(&mut w, &sched);
            }

            fn wait_until_z_ok(_what: &str, mut ready: impl FnMut() -> bool) -> bool {
                let deadline = Instant::now() + Duration::from_secs(2);
                while !ready() {
                    if Instant::now() >= deadline {
                        return false;
                    }
                    thread::sleep(ms(2));
                }
                true
            }

            /// L2 实例（T-Z8b / G29-D6(a)）：fire 内框架 panic（重臂 Clock 取样）⇒
            /// panics+1 且 P6′ 交接后正常退出（join Ok），不计 L3、由继任继续服务。
            #[test]
            fn t_z8b_l2_fire_panic_counted_and_p6_handoff() {
                struct RearmPanicClock {
                    inner: SystemClock,
                    armed: AtomicBool,
                    target_tid: Mutex<Option<std::thread::ThreadId>>,
                }
                impl Clock for RearmPanicClock {
                    fn now_instant(&self) -> Instant {
                        if self.armed.load(AtomicOrd::SeqCst)
                            && *self
                                .target_tid
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                == Some(thread::current().id())
                        {
                            std::panic::panic_any("L2_REARM_CLOCK_FAULT");
                        }
                        self.inner.now_instant()
                    }
                    fn now_system(&self) -> std::time::SystemTime {
                        self.inner.now_system()
                    }
                }
                let clock = Arc::new(RearmPanicClock {
                    inner: SystemClock,
                    armed: AtomicBool::new(false),
                    target_tid: Mutex::new(None),
                });
                let sched = Arc::new(Scheduler::new(clock.clone()));
                let cb_clk = clock.clone();
                sched
                    .every(Duration::from_millis(40), move || {
                        *cb_clk
                            .target_tid
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner) = Some(thread::current().id());
                        cb_clk.armed.store(true, AtomicOrd::SeqCst);
                    })
                    .unwrap()
                    .detach();
                let mut w = vec![sched.spawn_worker(), sched.spawn_worker()];
                wait_until_z("Every 首火回调 arm 时钟并触发 L2", || {
                    sched.panic_count() == 1
                });
                assert_eq!(sched.panic_count(), 1);
                assert_eq!(
                    sched.shared.z_test.l3_enter_cnt.load(AtomicOrd::Relaxed),
                    0,
                    "L2 命中不得冒泡到 L3"
                );
                wait_until_z("L2 退出 worker 完成 P6′ 落账", || {
                    sched
                        .shared
                        .z_test
                        .p6_exit_handoff_total
                        .load(AtomicOrd::Relaxed)
                        == 1
                });
                let dead_idx = w
                    .iter()
                    .position(|h| h.node.role() == Role::Exited)
                    .expect("恰一 worker 已退出");
                let dead_id = w[dead_idx].node.id;
                let jh = w[dead_idx].thread.take().unwrap();
                let (tx, rx) = mpsc::channel();
                thread::spawn(move || {
                    let _ = tx.send(jh.join());
                });
                let r = rx
                    .recv_timeout(Duration::from_secs(3))
                    .expect("L2 退出线程有界回收");
                assert!(r.is_ok(), "L2 退出必须正常 return（join Ok），实得 Err");
                assert_ne!(
                    sched.shared.gate_owner_id(),
                    Some(dead_id),
                    "死 owner 槽已交接"
                );
                assert!(sched.shared.check_gate_invariants());
                close_and_join_bounded(&mut w, &sched);
            }

            /// T-Z8b-L3 主套件：3 step × 2 poison_mode 共 6 格 + Gate CS poison 格全量执行。
            #[test]
            fn t_z8b_l3_six_grid_and_gate_poison() {
                super::run_l3_fault_case(1, 0, "L3_FAULT_RECLAIM");
                super::run_l3_fault_case(1, 1, "L3_FAULT_RECLAIM");
                super::run_l3_fault_case(2, 0, "L3_FAULT_CLOCK");
                super::run_l3_fault_case(2, 1, "L3_FAULT_CLOCK");
                super::run_l3_fault_case(3, 0, "L3_FAULT_ANCHOR");
                super::run_l3_fault_case(3, 1, "L3_FAULT_ANCHOR");
                super::run_l3_fault_case(4, 1, "L3_FAULT_GATE");
            }

            /// M-ZC-a/b 判别：H2 后、H3 前 generation 被 register 推进 ⇒ H3 必须弃
            /// 旧 d_b（本轮不提交）且重入 H2 后以新锚（<5s 而非旧 60s）进入下一次 H5。
            #[test]
            fn t_zb6_h3_recheck_abandons_stale_db() {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                let hold_a = cond_gate();
                let hold_guard = OpenOnDrop(Arc::clone(&hold_a));
                let a_entered = Arc::new(AtomicBool::new(false));
                let (ae2, ha2) = (Arc::clone(&a_entered), Arc::clone(&hold_a));
                sched
                    .after(Duration::ZERO, move || {
                        ae2.store(true, AtomicOrd::SeqCst);
                        block_on_gate(&ha2);
                    })
                    .unwrap()
                    .detach();
                let mut ws = vec![sched.spawn_worker()];
                wait_until_z("A 忙", || a_entered.load(AtomicOrd::SeqCst));
                sched
                    .after(Duration::from_secs(60), || {})
                    .unwrap()
                    .detach(); // 旧 d_b = 60s 远锚
                ws.push(sched.spawn_worker());
                let b_node = Arc::clone(&ws[1].node);
                let zt = &sched.shared.z_test;
                wait_until_z("B 初 H5 睡稳", || {
                    b_node.park_state.load(AtomicOrd::Relaxed)
                });
                thread::sleep(ms(15));

                zt.h2_dock.arm();
                unpark_node(&b_node);
                assert!(
                    zt.h2_dock.wait_entered(Duration::from_secs(3)),
                    "B 停在 H2 后 H3 前"
                );
                let gen0 = lock_gate(&sched.shared.gate).generation;
                let arm_gen0 = zt.backup_arm_gen.load(AtomicOrd::Relaxed);

                // H2 后 H3 前注入早锚 D（150ms 远早于旧 60s，gen 变为 g0+1）。
                sched
                    .after(Duration::from_millis(150), || {})
                    .unwrap()
                    .detach();
                assert_eq!(lock_gate(&sched.shared.gate).generation, gen0 + 1);

                zt.h3_dock.arm();
                zt.h2_dock.release();
                assert!(
                    zt.h3_dock.wait_entered(Duration::from_secs(3)),
                    "停在 H3 决策后"
                );
                assert_ne!(
                    zt.backup_phase.load(AtomicOrd::Relaxed),
                    ArmPhase::Committed as u8,
                    "M-ZC-a：generation 已变（g≠g0）H3 不得提交旧 d_b"
                );
                assert_eq!(
                    zt.backup_arm_gen.load(AtomicOrd::Relaxed),
                    arm_gen0,
                    "未产生新提交"
                );

                // 放行 H3 失败回环，在下一次 H5 入口核对 timeout 必须来自新锚 D（≈150ms）而非旧 60s。
                zt.e5_dock.arm();
                zt.h3_dock.release();
                assert!(
                    zt.e5_dock.wait_entered(Duration::from_secs(3)),
                    "M-ZC-b：复核失败必须重入后续到达 H5"
                );
                let next_to_ms = zt.last_h5_timeout_ms.load(AtomicOrd::Relaxed);
                zt.e5_dock.release();
                assert!(
                    next_to_ms < 5000,
                    "M-ZC-b：禁携带复用旧 60s d_b（实测下次 H5 timeout={next_to_ms}ms）"
                );
                assert_eq!(zt.h5_without_h2_reentry.load(AtomicOrd::Relaxed), 0);

                open_gate(&hold_a);
                drop(hold_guard);
                close_and_join_bounded(&mut ws, &sched);
            }

            /// M-ZC-c 判别：H4（H3 提交后、H5 前）落入的站点 token 必须存续到 H5
            /// 并令 H5 立即返回重采，禁在中间段被额外 park 吞掉。
            #[test]
            fn t_zb6_h4_token_survives_to_h5() {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                let hold_a = cond_gate();
                let hold_guard = OpenOnDrop(Arc::clone(&hold_a));
                let a_entered = Arc::new(AtomicBool::new(false));
                let (ae2, ha2) = (Arc::clone(&a_entered), Arc::clone(&hold_a));
                sched
                    .after(Duration::ZERO, move || {
                        ae2.store(true, AtomicOrd::SeqCst);
                        block_on_gate(&ha2);
                    })
                    .unwrap()
                    .detach();
                let mut ws = vec![sched.spawn_worker()];
                wait_until_z("A 忙", || a_entered.load(AtomicOrd::SeqCst));
                sched
                    .after(Duration::from_secs(60), || {})
                    .unwrap()
                    .detach();
                ws.push(sched.spawn_worker());
                let zt = &sched.shared.z_test;
                zt.h4_dock.arm();
                assert!(zt.h4_dock.wait_entered(Duration::from_secs(3)), "B 须停 H4");
                assert_eq!(
                    zt.backup_phase.load(AtomicOrd::Relaxed),
                    ArmPhase::Committed as u8
                );

                let d_fired = Arc::new(AtomicU64::new(0));
                let df2 = Arc::clone(&d_fired);
                sched
                    .after(Duration::from_millis(80), move || {
                        df2.fetch_add(1, AtomicOrd::SeqCst);
                    })
                    .unwrap()
                    .detach();
                zt.h4_dock.release();
                wait_until_z(
                    "H4 窗 token 存活至 H5 ⇒ H5 立即返回并按期点火 D",
                    || d_fired.load(AtomicOrd::SeqCst) == 1,
                );
                assert!(zt.h5_return_total.load(AtomicOrd::Relaxed) >= 1);
                assert!(sched.shared.check_gate_invariants());
                open_gate(&hold_a);
                drop(hold_guard);
                close_and_join_bounded(&mut ws, &sched);
            }

            /// T-ZB3 变体 / M-ZB-g：backup B 领取 T1 时同 CS 清 backup、摘除表槽、
            /// E3 重选 C；B 持 T1 回调期间新到期的第二任务 D2 由 C 领取点火。
            #[test]
            fn t_zb3_backup_claim_clears_and_reelects_second_task() {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                let hold_a = cond_gate();
                let hold_t1 = cond_gate();
                let ga_guard = OpenOnDrop(Arc::clone(&hold_a));
                let gt_guard = OpenOnDrop(Arc::clone(&hold_t1));
                let ea = Arc::new(AtomicBool::new(false));
                let (ea2, ha2) = (Arc::clone(&ea), Arc::clone(&hold_a));
                sched
                    .after(Duration::ZERO, move || {
                        ea2.store(true, AtomicOrd::SeqCst);
                        block_on_gate(&ha2);
                    })
                    .unwrap()
                    .detach();
                let mut ws = vec![sched.spawn_worker()];
                wait_until_z("A 忙", || ea.load(AtomicOrd::SeqCst));
                let a_id = sched.shared.gate_owner_id().unwrap();
                ws.push(sched.spawn_worker());
                wait_until_z("B 当选 backup", || sched.shared.backup_armed_count() == 1);
                let b_id = sched.shared.gate_backup_id().unwrap();
                ws.push(sched.spawn_worker());
                wait_until_z("C 入表且 backup 仍 B", || {
                    sched.shared.gate_waiter_len() == 2
                        && sched.shared.gate_backup_id() == Some(b_id)
                });
                let c_id = ws
                    .iter()
                    .map(|h| h.node.id)
                    .find(|&id| id != a_id && id != b_id)
                    .unwrap();
                let b_node = Arc::clone(&ws.iter().find(|h| h.node.id == b_id).unwrap().node);

                let t1_entered = Arc::new(AtomicBool::new(false));
                let (te2, ht2) = (Arc::clone(&t1_entered), Arc::clone(&hold_t1));
                sched
                    .after(Duration::from_millis(30), move || {
                        te2.store(true, AtomicOrd::SeqCst);
                        block_on_gate(&ht2);
                    })
                    .unwrap()
                    .detach();
                wait_until_z("B 领取 T1 并进 T1 回调门", || {
                    t1_entered.load(AtomicOrd::SeqCst)
                });
                assert_eq!(
                    sched.shared.gate_backup_id(),
                    Some(c_id),
                    "M-ZB-g：P2b④ claim 须清 backup 并 E3 提升 C"
                );
                assert_eq!(
                    b_node.wait_slot.load(AtomicOrd::Relaxed),
                    SLOT_NONE,
                    "领取者自清表槽"
                );
                assert!(
                    !sched.shared.gate_snapshot_for_test().2.contains(&b_id),
                    "B 不在 waiters"
                );
                assert!(sched.shared.check_gate_invariants());

                let d2_fired = Arc::new(AtomicU64::new(0));
                let df2 = Arc::clone(&d2_fired);
                sched
                    .after(Duration::from_millis(40), move || {
                        df2.fetch_add(1, AtomicOrd::SeqCst);
                    })
                    .unwrap()
                    .detach();
                wait_until_z(
                    "第二到期任务由重选的新 backup C 点火（B 与 A 均忙）",
                    || d2_fired.load(AtomicOrd::SeqCst) == 1,
                );
                open_gate(&hold_t1);
                open_gate(&hold_a);
                drop(ga_guard);
                drop(gt_guard);
                close_and_join_bounded(&mut ws, &sched);
            }

            /// T-ZB2a 唯一性变体 / M-ZB-h：B 已当选并在 H5 睡中，C 后续 publish 不得
            /// 覆盖已有 backup 形成双在 H5 睡的「双臂观察者」。
            #[test]
            fn t_zb2_unique_backup_single_h5_armed() {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                let hold_a = cond_gate();
                let hold_guard = OpenOnDrop(Arc::clone(&hold_a));
                let ea = Arc::new(AtomicBool::new(false));
                let (ea2, ha2) = (Arc::clone(&ea), Arc::clone(&hold_a));
                sched
                    .after(Duration::ZERO, move || {
                        ea2.store(true, AtomicOrd::SeqCst);
                        block_on_gate(&ha2);
                    })
                    .unwrap()
                    .detach();
                let mut ws = vec![sched.spawn_worker()];
                wait_until_z("A 忙", || ea.load(AtomicOrd::SeqCst));
                ws.push(sched.spawn_worker());
                let b_id = {
                    wait_until_z("B 当选 backup 并入 H5 睡", || {
                        sched.shared.backup_armed_count() == 1
                            && ws[1].node.park_state.load(AtomicOrd::Relaxed)
                    });
                    sched.shared.gate_backup_id().unwrap()
                };
                assert_eq!(b_id, ws[1].node.id);
                ws.push(sched.spawn_worker()); // C：在 owner busy、backup 已有时 publish
                thread::sleep(ms(80));
                assert_eq!(
                    sched.shared.gate_backup_id(),
                    Some(b_id),
                    "M-ZB-h：已有 backup 不得被新 publish 覆盖"
                );
                assert_eq!(
                    sched.shared.z_test.max_h5_inflight.load(AtomicOrd::Relaxed),
                    1,
                    "H5 同时在睡 backup ≤ 1"
                );
                assert_eq!(sched.shared.backup_armed_count(), 1);
                assert!(sched.shared.check_gate_invariants());
                open_gate(&hold_a);
                drop(hold_guard);
                close_and_join_bounded(&mut ws, &sched);
            }

            /// 同步直调 `p6_prime_l3_safe`（零线程调度不确定性）：owner 退位 pop 继任
            /// 置 `owner_armed=false`（任命转换窗，禁直接 armed 入睡）；backup 退出先自清+E3。
            #[test]
            fn t_p6_prime_synchronous_successor_invariants() {
                // Case 1：owner 退位，waiters={B} ⇒ timer_owner=B、owner_armed=false（先 ④ 后臂）。
                let gate: Mutex<GateState> = Mutex::new(GateState::new());
                let w_owner = Arc::new(WorkerNode::new(1001));
                let w_b = Arc::new(WorkerNode::new(1002));
                {
                    let mut g = gate.lock().unwrap_or_else(PoisonError::into_inner);
                    g.timer_owner = Some(Arc::clone(&w_owner));
                    g.owner_armed = true; // armed owner 被打断/异常退出
                    g.waiters.push(Arc::clone(&w_b));
                    w_b.wait_slot.store(0, AtomicOrd::Relaxed);
                }
                let ok1 = p6_prime_l3_safe(&gate, &w_owner);
                assert!(ok1, "P6′ 自洽校验必须通过");
                {
                    let g = gate.lock().unwrap_or_else(PoisonError::into_inner);
                    assert_eq!(
                        g.timer_owner.as_ref().map(|o| o.id),
                        Some(w_b.id),
                        "M-Z8：pop 继任非 None"
                    );
                    assert!(
                        !g.owner_armed,
                        "M-Z8b-b：继任为未臂转换窗（先首入口 ④ 重检再 ⑥′ 定稿）"
                    );
                    assert_eq!(
                        w_b.pending_role.load(AtomicOrd::Relaxed),
                        Role::TimerOwner as u8
                    );
                    assert_eq!(slot_of(&w_b), None);
                    assert!(g.waiters.is_empty() && g.backup.is_none());
                    assert_eq!(w_owner.role(), Role::Exited);
                }

                // Case 2：owner_busy 下 backup B2 退出 ⇒ 自清槽 + E3 提升余表末位 C（非 self）。
                let gate2: Mutex<GateState> = Mutex::new(GateState::new());
                let n_owner = Arc::new(WorkerNode::new(2001));
                let n_b2 = Arc::new(WorkerNode::new(2002));
                let n_c = Arc::new(WorkerNode::new(2003));
                {
                    let mut g = gate2.lock().unwrap_or_else(PoisonError::into_inner);
                    g.timer_owner = Some(Arc::clone(&n_owner));
                    g.owner_armed = false;
                    g.waiters.push(Arc::clone(&n_b2)); // idx 0
                    g.waiters.push(Arc::clone(&n_c)); // idx 1
                    n_b2.wait_slot.store(0, AtomicOrd::Relaxed);
                    n_c.wait_slot.store(1, AtomicOrd::Relaxed);
                    g.backup = Some(Arc::clone(&n_b2));
                }
                assert!(p6_prime_l3_safe(&gate2, &n_b2));
                {
                    let g = gate2.lock().unwrap_or_else(PoisonError::into_inner);
                    assert_eq!(
                        g.backup.as_ref().map(|b| b.id),
                        Some(n_c.id),
                        "E3 提升 C 且 C≠self"
                    );
                    assert_eq!(slot_of(&n_c), Some(0), "swap_remove 后 C 槽位修正为 0");
                    assert_eq!(g.waiters.len(), 1);
                    assert_eq!(
                        g.timer_owner.as_ref().map(|o| o.id),
                        Some(n_owner.id),
                        "owner 不变"
                    );
                }
            }

            #[test]
            fn t_zb6_mzc_h_spurious_recheck() {
                super::z_force_spurious_discharge_and_h2_recheck_ledger();
            }

            /// M-ZC-g 判别：timeout 返回 discharged 后必须先回 LP-1/H2 重检再进 H5，
            /// 禁携带旧 timeout 形成 H5→H5 直回路（簿记探针直判，不靠 token 掩护）。
            /// M-ZB-c 判别：B 冻结在 SettleGate 停靠上（无法自行跑 P6′/E1 自愈），主线程
            /// 同步调 P4′ stop(B) 后即刻核对 E3 已同 CS 提升 C（禁等懒 E1 修复造成假绿）。
            #[test]
            fn t_zb3_p4p_sync_e3_promotes_without_lazy_mask() {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                let hold_a = cond_gate();
                let hold_guard = OpenOnDrop(Arc::clone(&hold_a));
                let a_entered = Arc::new(AtomicBool::new(false));
                let (ae2, ha2) = (Arc::clone(&a_entered), Arc::clone(&hold_a));
                sched
                    .after(Duration::ZERO, move || {
                        ae2.store(true, AtomicOrd::SeqCst);
                        block_on_gate(&ha2);
                    })
                    .unwrap()
                    .detach();
                let mut ws = vec![sched.spawn_worker()];
                wait_until_z("A owner 忙", || a_entered.load(AtomicOrd::SeqCst));
                ws.push(sched.spawn_worker());
                wait_until_z("B 为 backup", || sched.shared.backup_armed_count() == 1);
                let b_id = sched.shared.gate_backup_id().unwrap();
                assert_eq!(b_id, ws[1].node.id);
                ws.push(sched.spawn_worker());
                let c_id = ws[2].node.id;
                wait_until_z("C 在 waiters 表内且 backup 仍 B", || {
                    sched.shared.gate_waiter_len() == 2
                        && sched.shared.gate_backup_id() == Some(b_id)
                });
                let zt = &sched.shared.z_test;
                zt.h4_dock.arm();
                // 唤醒 B 走到 H4 停靠（若在初 H5 睡中，unpark 促其完成一轮进 e4 边）
                unpark_node(&ws[1].node);
                assert!(
                    zt.h4_dock.wait_entered(Duration::from_secs(3)),
                    "B 冻结在 h4_dock"
                );
                let b_node = Arc::clone(&ws[1].node);
                stop_worker_node(&sched.shared, &b_node);
                assert_eq!(
                    sched.shared.gate_backup_id(),
                    Some(c_id),
                    "P4′ 返回瞬间 E3 必须已同步提升 C（B 仍冻在闸上未跑任何自救代码）"
                );
                assert!(sched.shared.check_gate_invariants());
                zt.h4_dock.release();
                wait_until_z("被 stop 的 B 随后退出", || {
                    b_node.role() == Role::Exited
                });
                assert!(sched.shared.check_gate_invariants());
                open_gate(&hold_a);
                drop(hold_guard);
                close_and_join_bounded(&mut ws, &sched);
            }

            #[test]
            fn t_zb6_timeout_discharge_rechecks_before_next_h5() {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                let hold_a = cond_gate();
                let hold_guard = OpenOnDrop(Arc::clone(&hold_a));
                let a_entered = Arc::new(AtomicBool::new(false));
                let (ae2, ha2) = (Arc::clone(&a_entered), Arc::clone(&hold_a));
                sched
                    .after(Duration::ZERO, move || {
                        ae2.store(true, AtomicOrd::SeqCst);
                        block_on_gate(&ha2);
                    })
                    .unwrap()
                    .detach();
                let mut ws = vec![sched.spawn_worker()];
                wait_until_z("A 忙", || a_entered.load(AtomicOrd::SeqCst));
                sched
                    .after(Duration::from_millis(130), || {})
                    .unwrap()
                    .detach();
                ws.push(sched.spawn_worker());
                let b_node = Arc::clone(&ws[1].node);
                let zt = &sched.shared.z_test;
                wait_until_z("B 进入 H5 睡", || {
                    b_node.park_state.load(AtomicOrd::Relaxed)
                });
                let up0 = b_node.unpark_count.load(AtomicOrd::Relaxed);
                wait_until_z("首个 H5 自然 timeout 返回", || {
                    zt.h5_return_total.load(AtomicOrd::Relaxed) >= 1
                });
                assert_eq!(
                    b_node.unpark_count.load(AtomicOrd::Relaxed),
                    up0,
                    "首 H5 返回零 token 干扰"
                );
                thread::sleep(ms(120));
                assert_eq!(
                    zt.h5_without_h2_reentry.load(AtomicOrd::Relaxed),
                    0,
                    "M-ZC-g：timeout discharge 后再次进入 H5 之间必有 H2 State 重读"
                );
                open_gate(&hold_a);
                drop(hold_guard);
                close_and_join_bounded(&mut ws, &sched);
            }

            /// P1-1：在表 plain B2（不在 backup 槽）被定向唤醒走 LP-3 `Claim` 后，
            /// 其表槽与 `waiters` 成员资格必须摘除；B2 回调持住期间即使清空 backup 并
            /// 触发 `reconcile_backup`（E3），也绝不会把 Running 的 B2 选成 backup。
            #[test]
            fn z_lp3_plain_claim_removes_waiter_slot_and_not_e3_target() {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                let hold_a = cond_gate();
                let cb_d = cond_gate();
                let ha_guard = OpenOnDrop(Arc::clone(&hold_a));
                let hd_guard = OpenOnDrop(Arc::clone(&cb_d));
                let ea = Arc::new(AtomicBool::new(false));
                let (ea2, ha2) = (Arc::clone(&ea), Arc::clone(&hold_a));
                sched
                    .after(Duration::ZERO, move || {
                        ea2.store(true, AtomicOrd::SeqCst);
                        block_on_gate(&ha2);
                    })
                    .unwrap()
                    .detach();
                let mut ws = vec![sched.spawn_worker()];
                wait_until_z("A owner 忙持住", || ea.load(AtomicOrd::SeqCst));
                sched
                    .after(Duration::from_secs(60), || {})
                    .unwrap()
                    .detach();

                // B1 先成为 backup，并停到 h2_dock 闸上（B1 在 H2 后 SettleGate 上冻结）。
                ws.push(sched.spawn_worker());
                let b1_node = Arc::clone(&ws[1].node);
                wait_until_z("B1 当选 backup", || {
                    sched.shared.gate_backup_id() == Some(b1_node.id)
                });
                sched.shared.z_test.h2_dock.arm();
                unpark_node(&b1_node);
                assert!(
                    sched
                        .shared
                        .z_test
                        .h2_dock
                        .wait_entered(Duration::from_secs(3)),
                    "B1 停在 h2_dock"
                );

                // B2 后入表 ⇒ plain waiter（backup 已被 B1 占用）。
                ws.push(sched.spawn_worker());
                let b2_node = Arc::clone(&ws[2].node);
                let b2_id = b2_node.id;
                wait_until_z("B2 以 plain 在 waiters 表内", || {
                    sched.shared.gate_waiter_len() == 2
                        && slot_of(&b2_node).is_some()
                        && sched.shared.gate_backup_id() == Some(b1_node.id)
                });

                let d_entered = Arc::new(AtomicBool::new(false));
                let (de2, cd2) = (Arc::clone(&d_entered), Arc::clone(&cb_d));
                sched
                    .after(Duration::ZERO, move || {
                        de2.store(true, AtomicOrd::SeqCst);
                        block_on_gate(&cd2);
                    })
                    .unwrap()
                    .detach();
                thread::sleep(ms(10));
                assert!(
                    sched.shared.gate_waiter_len() == 2,
                    "B2 仍在表内未领任务（前置条件）"
                );

                // 只唤醒 plain B2：B1 仍冻在 h2_dock 闸上、A 仍冻在回调门 ⇒ B2 必走 LP-3 Claim。
                unpark_node(&b2_node);
                wait_until_z("B2 经 LP-3 领取 D 并进入回调", || {
                    d_entered.load(AtomicOrd::SeqCst)
                });

                assert_eq!(
                    b2_node.role(),
                    Role::Running,
                    "B2 正在执行回调（Running 身份）"
                );
                assert_eq!(
                    slot_of(&b2_node),
                    None,
                    "M-LP3-NOSLOT：LP-3 Claim 后 wait_slot 必须清空"
                );
                assert!(
                    !sched.shared.gate_snapshot_for_test().2.contains(&b2_id),
                    "M-LP3-NOSLOT：LP-3 Claim 后 B2 不得仍在 waiters 表内"
                );

                // B2 回调持住期间触发 E3 reconcile（甚至先清空 backup 强制重选）：B2 不得入选。
                {
                    let mut g = lock_gate(&sched.shared.gate);
                    g.backup = None;
                    sched.shared.reconcile_backup(&mut g);
                }
                let after_b = sched.shared.gate_backup_id();
                assert!(
                    after_b.is_none_or(|id| id != b2_id),
                    "Running 的 B2 不得被 E3 选为 backup（实得 {after_b:?}）"
                );
                assert!(
                    sched.shared.check_gate_invariants(),
                    "含『waiters 内无 Running 节点』名册探针"
                );

                open_gate(&cb_d);
                open_gate(&hold_a);
                drop(hd_guard);
                drop(ha_guard);
                sched.shared.z_test.h2_dock.release();
                close_and_join_bounded(&mut ws, &sched);
            }

            /// P2-2（G-R52-2）：`backup_elect_dock` 两轮可复现停靠在 E1 CS 内。
            /// 纪律：停靠期间主线程只用该 dock 自身方法与不取 Gate 锁的锁外原子读，
            /// 先 `release()` 再读任何 Gate 状态。
            #[test]
            fn z_dock_backup_elect_cs_reproducible_two_rounds() {
                for round in 0..2 {
                    let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                    let hold = cond_gate();
                    let hold_guard = OpenOnDrop(Arc::clone(&hold));
                    let ea = Arc::new(AtomicBool::new(false));
                    let (ea2, hg) = (Arc::clone(&ea), Arc::clone(&hold));
                    sched
                        .after(Duration::ZERO, move || {
                            ea2.store(true, AtomicOrd::SeqCst);
                            block_on_gate(&hg);
                        })
                        .unwrap()
                        .detach();
                    let mut ws = vec![sched.spawn_worker()];
                    wait_until_z("owner A 忙", || ea.load(AtomicOrd::SeqCst));

                    sched.shared.z_test.backup_elect_dock.arm();
                    ws.push(sched.spawn_worker());
                    let b_node = Arc::clone(&ws[1].node);
                    assert!(
                        sched
                            .shared
                            .z_test
                            .backup_elect_dock
                            .wait_entered(Duration::from_secs(3)),
                        "round {round}：E1 选举 CS 停靠必须进入"
                    );
                    // 持 Gate 停靠期间：仅锁外原子读（禁 lock_gate / Gate 探针）。
                    assert_eq!(
                        b_node.role(),
                        Role::WorkWaiter,
                        "round {round}：入表后停在 E1 CS 内"
                    );
                    assert!(
                        Arc::strong_count(&b_node) >= 2,
                        "名册持有该节点强引用（E1 已写入）"
                    );

                    sched.shared.z_test.backup_elect_dock.release(); // 先放行再查 Gate
                    let b_id = b_node.id;
                    wait_until_z("放行后 backup 身份落定且名册自洽", || {
                        sched.shared.gate_backup_id() == Some(b_id)
                            && sched.shared.check_gate_invariants()
                    });
                    open_gate(&hold);
                    drop(hold_guard);
                    close_and_join_bounded(&mut ws, &sched);
                }
            }

            /// P2-2（G-R52-2）：`backup_reelect_dock` 两轮可复现停靠在 E3 提升 CS 内。
            /// `stop_worker_node` 在独立线程执行（它会持 Gate 停在该 dock 上）；
            /// 主线程停靠期间绝不取 Gate 锁，先 `release()` 再读 Gate 状态。
            #[test]
            fn z_dock_backup_reelect_cs_reproducible_two_rounds() {
                for round in 0..2 {
                    let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                    let hold = cond_gate();
                    let hold_guard = OpenOnDrop(Arc::clone(&hold));
                    let ea = Arc::new(AtomicBool::new(false));
                    let (ea2, hg) = (Arc::clone(&ea), Arc::clone(&hold));
                    sched
                        .after(Duration::ZERO, move || {
                            ea2.store(true, AtomicOrd::SeqCst);
                            block_on_gate(&hg);
                        })
                        .unwrap()
                        .detach();
                    let mut ws = vec![sched.spawn_worker()];
                    wait_until_z("A 忙", || ea.load(AtomicOrd::SeqCst));
                    ws.push(sched.spawn_worker());
                    wait_until_z("B 当选 backup", || sched.shared.backup_armed_count() == 1);
                    ws.push(sched.spawn_worker());
                    wait_until_z("C 已入 waiters 表（仍 1 backup）", || {
                        sched.shared.gate_waiter_len() == 2
                            && sched.shared.backup_armed_count() == 1
                    });
                    let (b_node, c_id) = {
                        let b_id = sched.shared.gate_backup_id().unwrap();
                        assert_eq!(b_id, ws[1].node.id);
                        let c_id = ws[2].node.id;
                        let bn = Arc::clone(&ws.iter().find(|h| h.node.id == b_id).unwrap().node);
                        (bn, c_id)
                    };

                    sched.shared.z_test.backup_reelect_dock.arm();
                    let s2 = Arc::clone(&sched);
                    let bn2 = Arc::clone(&b_node);
                    let t_stop = thread::spawn(move || stop_worker_node(&s2.shared, &bn2));
                    assert!(
                        sched
                            .shared
                            .z_test
                            .backup_reelect_dock
                            .wait_entered(Duration::from_secs(3)),
                        "round {round}：E3 提升 CS 停靠必须进入"
                    );
                    // 停靠期间（Gate 锁被停靠线程持有）：只用锁外原子字段。
                    assert!(
                        b_node.stop.load(AtomicOrd::SeqCst),
                        "round {round}：stop 信标已在 Gate CS 置位"
                    );

                    sched.shared.z_test.backup_reelect_dock.release(); // 先放行
                    t_stop.join().expect("P4′ 线程放行后完成退出");

                    assert_eq!(
                        sched.shared.gate_backup_id(),
                        Some(c_id),
                        "round {round}：放行后核对 E3 提升的 C"
                    );
                    assert!(sched.shared.check_gate_invariants());
                    open_gate(&hold);
                    drop(hold_guard);
                    close_and_join_bounded(&mut ws, &sched);
                }
            }

            /// P2-1：非零 `park_timeout`（120ms）纯自然到期（零 unpark）后测试簿记
            /// `timeout_ret_cnt` 恰 +1、`tok_ret_cnt` 不变，且 `phase == discharged`；
            /// 协议决策不依赖返回归因。
            #[test]
            fn z_h5_nonzero_park_timeout_counted_as_timeout_not_token() {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                let hold_a = cond_gate();
                let hold_guard = OpenOnDrop(Arc::clone(&hold_a));
                let ea = Arc::new(AtomicBool::new(false));
                let (ea2, ha2) = (Arc::clone(&ea), Arc::clone(&hold_a));
                sched
                    .after(Duration::ZERO, move || {
                        ea2.store(true, AtomicOrd::SeqCst);
                        block_on_gate(&ha2);
                    })
                    .unwrap()
                    .detach();
                let mut ws = vec![sched.spawn_worker()];
                wait_until_z("A 忙", || ea.load(AtomicOrd::SeqCst));

                // B 入表前布防 tau0_dock，120ms 非零 deadline 作为唯一锚。
                let zt = &sched.shared.z_test;
                zt.tau0_dock.arm();
                sched
                    .after(Duration::from_millis(120), || {})
                    .unwrap()
                    .detach();
                ws.push(sched.spawn_worker());
                let b_node = Arc::clone(&ws[1].node);
                wait_until_z("B 进入 120ms H5 睡态", || {
                    b_node.park_state.load(AtomicOrd::Relaxed)
                });
                thread::sleep(ms(10));
                let up0 = b_node.unpark_count.load(AtomicOrd::Relaxed);
                let t0 = zt.timeout_ret_cnt.load(AtomicOrd::Relaxed);
                let tok0 = zt.tok_ret_cnt.load(AtomicOrd::Relaxed);

                assert!(
                    zt.tau0_dock.wait_entered(Duration::from_secs(3)),
                    "B 超时醒来停在 τ0"
                );
                assert_eq!(
                    b_node.unpark_count.load(AtomicOrd::Relaxed),
                    up0,
                    "睡中零 unpark"
                );
                assert_eq!(
                    zt.timeout_ret_cnt.load(AtomicOrd::Relaxed),
                    t0 + 1,
                    "120ms 自然超时必须计 timeout_ret_cnt 恰 +1"
                );
                assert_eq!(
                    zt.tok_ret_cnt.load(AtomicOrd::Relaxed),
                    tok0,
                    "timeout 不得误计 tok_ret_cnt"
                );
                assert_eq!(
                    zt.backup_phase.load(AtomicOrd::Relaxed),
                    ArmPhase::Discharged as u8,
                    "phase 恒 discharged"
                );
                zt.tau0_dock.release();

                open_gate(&hold_a);
                drop(hold_guard);
                close_and_join_bounded(&mut ws, &sched);
            }

            /// CI MISSED（`reclaimed > 0` → `>= 0`）核查与扫描探针：
            /// - Part A 构造「达代数阈值、真执行全堆扫描（tombstone_scans +1）、比例不足
            ///   不重建」⇒ 返回 0，零站点 3 通知（gen 增量 0、owner unpark 增量 0）；
            /// - Part B 构造达重建阈扫描 ⇒ `rebuild_scans` +1 且 `reclaimed == 16`（证明
            ///   探针有效，并实证重建分支恒 `reclaimed >= 16`）。
            #[test]
            fn z_reclaim_scanned_zero_reclaim_and_rebuild_probe() {
                // Part A：扫描但 0 回收（比例不足），owner 持住回调不抢跑 reclaim。
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                let hold2 = cond_gate();
                let hold_guard = OpenOnDrop(Arc::clone(&hold2));
                let hg2 = Arc::clone(&hold2);
                let entered2 = Arc::new(AtomicBool::new(false));
                let e2b = Arc::clone(&entered2);
                sched
                    .after(Duration::from_millis(10), move || {
                        e2b.store(true, AtomicOrd::SeqCst);
                        block_on_gate(&hg2);
                    })
                    .unwrap()
                    .detach();
                let w = sched.spawn_worker();
                let mut ws = vec![w];
                wait_until_z("owner A 阻塞在回调中", || {
                    entered2.load(AtomicOrd::SeqCst)
                });
                let owner_node = {
                    let g = lock_gate(&sched.shared.gate);
                    Arc::clone(g.timer_owner.as_ref().expect("owner 在册"))
                };
                assert_eq!(owner_node.id, ws[0].node.id);

                let mut th = Vec::new();
                for _ in 0..16 {
                    th.push(sched.after(Duration::from_secs(3600), || {}).unwrap());
                }
                for h in &th {
                    assert!(h.cancel());
                }
                drop(th); // 16 墓碑（3600s）
                for _ in 0..84 {
                    sched
                        .after(Duration::from_secs(7200), || {})
                        .unwrap()
                        .detach();
                } // 84 存活（7200s）⇒ 总堆 ≈ 100+，resident=16，16×4 < total ⇒ 比例不足不重建

                let zt = &sched.shared.z_test;
                let (g0, u0, ts0, rb0) = (
                    lock_gate(&sched.shared.gate).generation,
                    owner_node.unpark_count.load(AtomicOrd::Relaxed),
                    zt.tombstone_scans.load(AtomicOrd::Relaxed),
                    zt.rebuild_scans.load(AtomicOrd::Relaxed),
                );
                let reclaimed = sched.reclaim_cancelled();
                assert_eq!(reclaimed, 0, "比例不足扫描返回 0");
                assert_eq!(
                    zt.tombstone_scans.load(AtomicOrd::Relaxed),
                    ts0 + 1,
                    "确证真执行了一次全堆扫描（非 FLOOR 早退）"
                );
                assert_eq!(
                    zt.rebuild_scans.load(AtomicOrd::Relaxed),
                    rb0,
                    "比例不足未进重建分支"
                );
                assert_eq!(
                    lock_gate(&sched.shared.gate).generation,
                    g0,
                    "扫描后 0 回收 ⇒ gen 增量 0"
                );
                assert_eq!(
                    owner_node.unpark_count.load(AtomicOrd::Relaxed),
                    u0,
                    "owner unpark 增量 == 0"
                );
                open_gate(&hold2);
                drop(hold_guard);
                close_and_join_bounded(&mut ws, &sched);

                // Part B：独立新实例触发真重建，验证 `rebuild_scans` 计数与重建下界。
                let s2 = Scheduler::new(Arc::new(SystemClock));
                let mut th2 = Vec::new();
                for _ in 0..16 {
                    th2.push(s2.after(Duration::from_secs(3600), || {}).unwrap());
                }
                for h in &th2 {
                    assert!(h.cancel());
                }
                drop(th2);
                for _ in 0..16 {
                    s2.after(Duration::from_secs(7200), || {}).unwrap().detach();
                }
                let rb2_0 = s2.shared.z_test.rebuild_scans.load(AtomicOrd::Relaxed);
                let r2 = s2.reclaim_cancelled();
                assert_eq!(
                    s2.shared.z_test.rebuild_scans.load(AtomicOrd::Relaxed),
                    rb2_0 + 1,
                    "rebuild_scans 探针随重建 +1"
                );
                assert_eq!(r2, 16, "16×4≥32 重建摘除全部 16 墓碑");
                s2.close();
            }
        }

        /// T-ZB6 三源 84 格参数化矩阵（§8.2 边 × 8.3 格账）：
        /// token 36 = {e0..e5}×6 操作；timeout 24 = τ0×6 + {e0,e1,e2}×6；spurious 24 同构于 τ0_sp。
        mod z_tzb6_matrix {
            use super::*;
            use super::{close_and_join_bounded, join_bounded};

            #[derive(Clone, Copy, Debug, PartialEq, Eq)]
            enum WakeSrc {
                Token,
                Timeout,
                Spurious,
            }
            #[derive(Clone, Copy, Debug, PartialEq, Eq)]
            enum CellEdge {
                E0,
                E1,
                E2,
                E3,
                E4,
                E5,
                Tau0,
                Tau0Sp,
            }
            #[derive(Clone, Copy, Debug, PartialEq, Eq)]
            enum CellOp {
                Register,
                Cancel,
                Reclaim,
                Rearm,
                Stop,
                Close,
            }

            const OPS: [CellOp; 6] = [
                CellOp::Register,
                CellOp::Cancel,
                CellOp::Reclaim,
                CellOp::Rearm,
                CellOp::Stop,
                CellOp::Close,
            ];

            fn gen_of(sched: &Scheduler) -> u64 {
                lock_gate(&sched.shared.gate).generation
            }

            /// 把 backup B 定位到目标边停靠点，返回 `(active_dock, guard 放锁状态证明已在外)`。
            /// 所有停靠均在 SettleGate（B 不持 Gate/State 锁）。
            fn position_backup<'a>(
                b_node: &Arc<WorkerNode>,
                zt: &'a ZTestInfra,
                src: WakeSrc,
                edge: CellEdge,
            ) -> &'a SettleGate {
                let ctx = format!("{src:?}/{edge:?} 定位");
                match src {
                    WakeSrc::Token => {
                        // 初 H5 已睡稳（owner_armed 不影响 backup 身份）。
                        wait_until_z("B 初 H5 睡稳", || {
                            b_node.park_state.load(AtomicOrd::Relaxed)
                        });
                        thread::sleep(ms(15));
                        let up0 = b_node.unpark_count.load(AtomicOrd::Relaxed);
                        let h5_tot0 = zt.h5_return_total.load(AtomicOrd::Relaxed);
                        match edge {
                            CellEdge::E0 => {
                                zt.e0_dock.arm();
                                unpark_node(b_node);
                                assert!(zt.e0_dock.wait_entered(Duration::from_secs(3)), "{ctx}");
                                assert!(
                                    b_node.unpark_count.load(AtomicOrd::Relaxed) > up0,
                                    "{ctx} token 醒"
                                );
                                assert!(
                                    zt.h5_return_total.load(AtomicOrd::Relaxed) > h5_tot0,
                                    "{ctx} 已跨过一次 H5"
                                );
                                assert_eq!(
                                    zt.backup_phase.load(AtomicOrd::Relaxed),
                                    ArmPhase::None as u8,
                                    "{ctx} none"
                                );
                                &zt.e0_dock
                            }
                            CellEdge::E1 => {
                                zt.h1_dock.arm();
                                unpark_node(b_node);
                                assert!(zt.h1_dock.wait_entered(Duration::from_secs(3)), "{ctx}");
                                assert_eq!(
                                    zt.backup_phase.load(AtomicOrd::Relaxed),
                                    ArmPhase::None as u8
                                );
                                &zt.h1_dock
                            }
                            CellEdge::E2 => {
                                zt.h2_dock.arm();
                                unpark_node(b_node);
                                assert!(zt.h2_dock.wait_entered(Duration::from_secs(3)), "{ctx}");
                                assert_eq!(
                                    zt.backup_phase.load(AtomicOrd::Relaxed),
                                    ArmPhase::None as u8
                                );
                                &zt.h2_dock
                            }
                            CellEdge::E3 => {
                                zt.h3_dock.arm();
                                unpark_node(b_node);
                                assert!(zt.h3_dock.wait_entered(Duration::from_secs(3)), "{ctx}");
                                assert_eq!(
                                    zt.backup_phase.load(AtomicOrd::Relaxed),
                                    ArmPhase::Committed as u8,
                                    "{ctx} H3 已提交 committed"
                                );
                                &zt.h3_dock
                            }
                            CellEdge::E4 => {
                                zt.h4_dock.arm();
                                unpark_node(b_node);
                                assert!(zt.h4_dock.wait_entered(Duration::from_secs(3)), "{ctx}");
                                assert_eq!(
                                    zt.backup_phase.load(AtomicOrd::Relaxed),
                                    ArmPhase::Committed as u8,
                                    "{ctx} H4 段仍 committed（未进 H5）"
                                );
                                &zt.h4_dock
                            }
                            CellEdge::E5 => {
                                // 二段：先 τ0 停在 discharged 点，再布防 e5_dock 于下一次 fresh H5 入口。
                                zt.tau0_dock.arm();
                                unpark_node(b_node);
                                assert!(
                                    zt.tau0_dock.wait_entered(Duration::from_secs(3)),
                                    "{ctx} τ0"
                                );
                                assert_eq!(
                                    zt.backup_phase.load(AtomicOrd::Relaxed),
                                    ArmPhase::Discharged as u8,
                                    "{ctx} τ0 discharged"
                                );
                                let tot_at_tau = zt.h5_return_total.load(AtomicOrd::Relaxed);
                                zt.e5_dock.arm();
                                zt.tau0_dock.release();
                                assert!(
                                    zt.e5_dock.wait_entered(Duration::from_secs(3)),
                                    "{ctx} e5"
                                );
                                assert_eq!(
                                    zt.h5_return_total.load(AtomicOrd::Relaxed),
                                    tot_at_tau,
                                    "{ctx} 重检后尚未完成第二次 H5"
                                );
                                assert_eq!(
                                    zt.backup_phase.load(AtomicOrd::Relaxed),
                                    ArmPhase::Pending as u8,
                                    "{ctx} 进入下一次 H5"
                                );
                                &zt.e5_dock
                            }
                            _ => unreachable!("token 源不含 τ0/τ0_sp"),
                        }
                    }
                    WakeSrc::Timeout => {
                        // 基态已停于 tau0_dock（调用前已构造好纯 timeout 返回）；直接 e0 场景切目标。
                        if edge == CellEdge::Tau0 {
                            return &zt.tau0_dock;
                        }
                        match edge {
                            CellEdge::E0 => {
                                zt.e0_dock.arm();
                                zt.tau0_dock.release();
                                assert!(zt.e0_dock.wait_entered(Duration::from_secs(3)), "{ctx}");
                                &zt.e0_dock
                            }
                            CellEdge::E1 => {
                                zt.h1_dock.arm();
                                zt.tau0_dock.release();
                                assert!(
                                    zt.h1_dock.wait_entered(Duration::from_secs(3)),
                                    "{ctx} role={:?} phase={} parked={} h5tot={}",
                                    b_node.role(),
                                    zt.backup_phase.load(AtomicOrd::Relaxed),
                                    b_node.park_state.load(AtomicOrd::Relaxed),
                                    zt.h5_return_total.load(AtomicOrd::Relaxed)
                                );
                                &zt.h1_dock
                            }
                            CellEdge::E2 => {
                                zt.h2_dock.arm();
                                zt.tau0_dock.release();
                                assert!(zt.h2_dock.wait_entered(Duration::from_secs(3)), "{ctx}");
                                &zt.h2_dock
                            }
                            _ => unreachable!("timeout 源扩展边仅 e0/e1/e2 与 τ0"),
                        }
                    }
                    WakeSrc::Spurious => {
                        if edge == CellEdge::Tau0Sp {
                            return &zt.tau0_sp_dock;
                        }
                        let tot0 = zt.h5_return_total.load(AtomicOrd::Relaxed);
                        let d_ref = match edge {
                            CellEdge::E0 => {
                                zt.e0_dock.arm();
                                zt.tau0_sp_dock.release();
                                assert!(zt.e0_dock.wait_entered(Duration::from_secs(3)), "{ctx}");
                                &zt.e0_dock
                            }
                            CellEdge::E1 => {
                                zt.h1_dock.arm();
                                zt.tau0_sp_dock.release();
                                assert!(zt.h1_dock.wait_entered(Duration::from_secs(3)), "{ctx}");
                                &zt.h1_dock
                            }
                            CellEdge::E2 => {
                                zt.h2_dock.arm();
                                zt.tau0_sp_dock.release();
                                assert!(zt.h2_dock.wait_entered(Duration::from_secs(3)), "{ctx}");
                                &zt.h2_dock
                            }
                            _ => unreachable!("spurious 源扩展边仅 e0/e1/e2 与 τ0_sp"),
                        };
                        assert_eq!(
                            zt.h5_return_total.load(AtomicOrd::Relaxed),
                            tot0,
                            "{ctx} spurious discharge 后直达目标边未夹带额外 H5"
                        );
                        d_ref
                    }
                }
            }

            fn run_one_cell(src: WakeSrc, edge: CellEdge, op: CellOp) {
                let ctx = format!("{src:?}/{edge:?}/{op:?}");
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                let hold_a = cond_gate();
                let hold_guard = OpenOnDrop(Arc::clone(&hold_a));
                let a_entered = Arc::new(AtomicBool::new(false));
                let (ae2, ha2) = (Arc::clone(&a_entered), Arc::clone(&hold_a));
                sched
                    .after(Duration::ZERO, move || {
                        ae2.store(true, AtomicOrd::SeqCst);
                        block_on_gate(&ha2);
                    })
                    .unwrap()
                    .detach();

                let mut ws = vec![sched.spawn_worker()];
                wait_until_z("A owner 忙持住", || {
                    a_entered.load(AtomicOrd::SeqCst) && sched.shared.gate_owner_id().is_some()
                });
                let a_id = sched.shared.gate_owner_id().unwrap();
                // 基锚：timeout 源用 110ms 短锚，其余 60s 远锚；A 已持住回调后再入堆防提前被领。
                let base_delay = if src == WakeSrc::Timeout {
                    Duration::from_millis(110)
                } else {
                    Duration::from_secs(60)
                };
                let h_base = sched.after(base_delay, || {}).unwrap();

                let zt = &sched.shared.z_test;
                if src == WakeSrc::Spurious {
                    zt.tau0_sp_dock.arm();
                    zt.arm_force_spurious();
                } else if src == WakeSrc::Timeout {
                    zt.tau0_dock.arm();
                }

                ws.push(sched.spawn_worker());
                let b_node = Arc::clone(&ws[1].node);
                let b_id = b_node.id;

                // 基态停靠：确认来源纯度（timeout 零 unpark；spurious 不消费 token）。
                match src {
                    WakeSrc::Token => {}
                    WakeSrc::Timeout => {
                        wait_until_z("B 进入初 H5 睡态", || {
                            b_node.park_state.load(AtomicOrd::Relaxed)
                        });
                        thread::sleep(ms(10));
                        let up_before = b_node.unpark_count.load(AtomicOrd::Relaxed);
                        let tret_before = zt.timeout_ret_cnt.load(AtomicOrd::Relaxed);
                        let tok_before = zt.tok_ret_cnt.load(AtomicOrd::Relaxed);
                        assert!(
                            zt.tau0_dock.wait_entered(Duration::from_secs(3)),
                            "{ctx} τ0 基态停靠"
                        );
                        assert_eq!(
                            b_node.unpark_count.load(AtomicOrd::Relaxed),
                            up_before,
                            "{ctx} timeout 返回前无任何 unpark 送达 ⇒ 纯自然到期返回"
                        );
                        assert_eq!(
                            zt.timeout_ret_cnt.load(AtomicOrd::Relaxed),
                            tret_before + 1,
                            "{ctx} timeout 组非零 park_timeout 自然到期必须真实计入 timeout_ret_cnt +1"
                        );
                        assert_eq!(
                            zt.tok_ret_cnt.load(AtomicOrd::Relaxed),
                            tok_before,
                            "{ctx} 纯 timeout 返回不得计入 tok_ret_cnt"
                        );
                        assert_eq!(
                            zt.backup_phase.load(AtomicOrd::Relaxed),
                            ArmPhase::Discharged as u8
                        );
                        if edge != CellEdge::Tau0 {
                            // 已证明 timeout 返回纯度后移除基锚（墓碑+主线程单锁剪除），防
                            // B 放行后在 LP-1 领取已到期基锚而走 E1 快径跳过 H1/H2 目标停靠。
                            assert!(h_base.cancel(), "{ctx} 基锚取消");
                            sched.prune_top_tombstones();
                        }
                    }
                    WakeSrc::Spurious => {
                        assert!(
                            zt.tau0_sp_dock.wait_entered(Duration::from_secs(3)),
                            "{ctx} τ0_sp 基态停靠"
                        );
                        assert_eq!(
                            zt.tok_ret_cnt.load(AtomicOrd::Relaxed),
                            zt.tok_ret_at_sp_return.load(AtomicOrd::Relaxed),
                            "{ctx} spurious 不消费 token"
                        );
                        assert_eq!(
                            zt.backup_phase.load(AtomicOrd::Relaxed),
                            ArmPhase::Discharged as u8
                        );
                    }
                }

                let active_dock: &SettleGate = position_backup(&b_node, zt, src, edge);

                // 格内注入六操作之一，并写死格终态/不变式判据（非恒真）。
                match op {
                    CellOp::Register => {
                        let g0 = gen_of(&sched);
                        let fired = Arc::new(AtomicU64::new(0));
                        let f2 = Arc::clone(&fired);
                        sched
                            .after(Duration::ZERO, move || {
                                f2.fetch_add(1, AtomicOrd::SeqCst);
                            })
                            .unwrap()
                            .detach();
                        assert_eq!(gen_of(&sched), g0 + 1, "{ctx} 站点 1 gen++ 恰 +1");
                        active_dock.release();
                        wait_until_z(
                            "Register 格早锚 D 在 SLO 内点火（owner A 仍忙）",
                            || fired.load(AtomicOrd::SeqCst) == 1,
                        );
                        assert!(
                            a_entered.load(AtomicOrd::SeqCst) && !is_gate_open(&hold_a),
                            "{ctx} owner 未靠重跑"
                        );
                    }
                    CellOp::Cancel => {
                        let x_fired = Arc::new(AtomicU64::new(0));
                        let xf2 = Arc::clone(&x_fired);
                        let hx = sched
                            .after(Duration::from_millis(120), move || {
                                xf2.fetch_add(1, AtomicOrd::SeqCst);
                            })
                            .unwrap();
                        let (g0, ce0) = (
                            gen_of(&sched),
                            sched.shared.cancel_epoch.load(AtomicOrd::Relaxed),
                        );
                        assert!(hx.cancel(), "{ctx} cancel CAS 赢");
                        assert!(!hx.cancel(), "{ctx} cancel 幂等输家返 false");
                        assert_eq!(gen_of(&sched), g0 + 1, "{ctx} 站点 2 仅赢家 gen++ 一次");
                        assert_eq!(
                            sched.shared.cancel_epoch.load(AtomicOrd::Relaxed),
                            ce0 + 1,
                            "{ctx} cancel_epoch 独立恰 +1（M-ZC-d）"
                        );
                        active_dock.release();
                        drop(hx);
                        // 存活 liveness：后续到期探针照常由 B 点火。
                        let probe = Arc::new(AtomicU64::new(0));
                        let p2 = Arc::clone(&probe);
                        sched
                            .after(Duration::ZERO, move || {
                                p2.fetch_add(1, AtomicOrd::SeqCst);
                            })
                            .unwrap()
                            .detach();
                        wait_until_z("Cancel 后 B 仍存活并点火后续探针", || {
                            probe.load(AtomicOrd::SeqCst) == 1
                        });
                        assert_eq!(x_fired.load(AtomicOrd::SeqCst), 0, "{ctx} 被取消项零点火");
                    }
                    CellOp::Reclaim => {
                        let mut th = Vec::new();
                        for _ in 0..16 {
                            th.push(sched.after(Duration::from_secs(180), || {}).unwrap());
                        }
                        for h in &th {
                            assert!(h.cancel());
                        }
                        drop(th);
                        // 16 次取消各有站点 2 gen++；reclaim 前封 gen 快照，断言站点 3 恰 gen++ 一次且不碰 cancel_epoch。
                        let (g0, ce0) = (
                            gen_of(&sched),
                            sched.shared.cancel_epoch.load(AtomicOrd::Relaxed),
                        );
                        let reclaimed = sched.reclaim_cancelled();
                        assert!(reclaimed >= 16, "{ctx} 清扫实际重建回收墓碑（{reclaimed}）");
                        assert_eq!(
                            gen_of(&sched),
                            g0 + 1,
                            "{ctx} 站点 3 reclaimed>0 恰 gen++ 一次"
                        );
                        assert_eq!(
                            sched.shared.cancel_epoch.load(AtomicOrd::Relaxed),
                            ce0,
                            "{ctx} reclaim 不改写 cancel_epoch"
                        );
                        // P1-2：放行后 B 必须真实完成至少一轮循环顶推进与 State/H2 重读
                        // （owner A 全程阻塞在 callback ⇒ worker_passes 增量只可能来自 B）。
                        let passes0 = sched.worker_passes();
                        let h2_0 = zt.h2_state_read_seq.load(AtomicOrd::Relaxed);
                        active_dock.release();
                        wait_until_z(
                            "Reclaim 格放行后 B 完成循环顶与 H2 State 重读",
                            || {
                                sched.worker_passes() > passes0
                                    && zt.h2_state_read_seq.load(AtomicOrd::Relaxed) > h2_0
                            },
                        );
                        // 非恒真格级后验：Reclaim 只删墓碑不改有效锚 ⇒ B 保持存活与
                        // 名册在册，重读后仍为非退出健康态，且无「幽灵表槽/Running 入表」。
                        assert_ne!(
                            b_node.role(),
                            Role::Exited,
                            "{ctx} Reclaim 格 B 未被告警/关闭须仍存活"
                        );
                        if edge == CellEdge::E0 || edge == CellEdge::E1 || edge == CellEdge::E2 {
                            // e0/e1/e2 Reclaim 列结局（锚不变/早醒安全）：B 保持 backup 名册覆盖不断档。
                            assert_eq!(
                                sched.shared.gate_backup_id(),
                                Some(b_id),
                                "{ctx} e0-e2 Reclaim 后 B 仍保有 backup 覆盖身份"
                            );
                        }
                        assert!(sched.shared.check_gate_invariants(), "{ctx} 放行重检后 INV");
                    }
                    CellOp::Rearm => {
                        let e_hits = Arc::new(AtomicU64::new(0));
                        let eh2 = Arc::clone(&e_hits);
                        let g0 = gen_of(&sched);
                        sched
                            .every(Duration::from_millis(25), move || {
                                eh2.fetch_add(1, AtomicOrd::SeqCst);
                            })
                            .unwrap()
                            .detach();
                        assert_eq!(gen_of(&sched), g0 + 1, "{ctx} Every 注册站点 1 gen+1");
                        active_dock.release();
                        // 重臂 push 后站点 4 义务：next 周期继续火 ⇒ 至少第 2 次命中（owner 仍忙）。
                        wait_until_z("站点 4 重臂传播后 Every 第 2 次点火", || {
                            e_hits.load(AtomicOrd::SeqCst) >= 2
                        });
                        assert!(sched.shared.check_gate_invariants(), "{ctx}");
                    }
                    CellOp::Stop => {
                        stop_worker_node(&sched.shared, &b_node);
                        assert!(b_node.stop.load(AtomicOrd::SeqCst), "{ctx} S2 信标已线性化");
                        active_dock.release();
                        wait_until_z("stop 目标 B 退出（S 结局）", || {
                            b_node.role() == Role::Exited
                        });
                        let (o, b, wids, ok, _) = sched.shared.gate_snapshot_for_test();
                        assert_ne!(o, Some(b_id), "{ctx} timer_owner 不含退出者");
                        assert_ne!(b, Some(b_id), "{ctx} backup 不含退出者");
                        assert!(!wids.contains(&b_id) && ok, "{ctx} waiters 无退出者槽");
                        assert!(!sched.is_closed(), "{ctx} stop 不关闸");
                    }
                    CellOp::Close => {
                        let t0 = Instant::now();
                        sched.close();
                        assert!(
                            t0.elapsed() < Duration::from_millis(500),
                            "{ctx} close 有界"
                        );
                        assert!(sched.is_closed(), "{ctx} X 义务消灭 closed");
                        assert!(
                            lock_gate(&sched.shared.gate).closed_g,
                            "{ctx} closed_g 已发布"
                        );
                        assert_eq!(sched.shared.backup_armed_count(), 0, "{ctx} D3 backup 清账");
                        active_dock.release();
                        let jh = ws[1].thread.take().expect("B JoinHandle 未取过");
                        join_bounded(jh, Duration::from_secs(3), "close 后 B 线程正常退出");
                        assert_eq!(b_node.role(), Role::Exited, "{ctx} B 角色 Exited");
                    }
                }

                // 统一恒等式（每格执行后核对 H5 三源返回账）与名册自洽。
                assert_eq!(
                    zt.h5_return_total.load(AtomicOrd::Relaxed),
                    zt.tok_ret_cnt.load(AtomicOrd::Relaxed)
                        + zt.timeout_ret_cnt.load(AtomicOrd::Relaxed)
                        + zt.sp_ret_cnt.load(AtomicOrd::Relaxed),
                    "{ctx} h5_return_total == tok + timeout + sp"
                );
                if op != CellOp::Close {
                    assert_eq!(
                        sched.shared.gate_owner_id(),
                        Some(a_id),
                        "{ctx} A 持住期间 owner 槽未变"
                    );
                } else {
                    assert_eq!(
                        sched.shared.gate_owner_id(),
                        None,
                        "{ctx} close 后 owner 槽已清"
                    );
                }
                assert!(sched.shared.check_gate_invariants(), "{ctx} 终态 INV");
                assert_eq!(
                    zt.h5_without_h2_reentry.load(AtomicOrd::Relaxed),
                    0,
                    "{ctx} M-ZC-g/h：两次 H5 进入之间必有 H2 State 重读"
                );

                open_gate(&hold_a);
                drop(hold_guard);
                close_and_join_bounded(&mut ws, &sched);
            }

            fn is_gate_open(g: &Arc<(Mutex<bool>, Condvar)>) -> bool {
                *g.0.lock().unwrap_or_else(PoisonError::into_inner)
            }

            #[test]
            fn t_zb6_three_source_84_cell_matrix() {
                let mut executed_cells = 0usize;
                let (mut n_token, mut n_timeout, mut n_spurious) = (0usize, 0usize, 0usize);

                for op in OPS {
                    for edge in [
                        CellEdge::E0,
                        CellEdge::E1,
                        CellEdge::E2,
                        CellEdge::E3,
                        CellEdge::E4,
                        CellEdge::E5,
                    ] {
                        run_one_cell(WakeSrc::Token, edge, op);
                        executed_cells += 1;
                        n_token += 1;
                    }
                }
                for op in OPS {
                    for edge in [CellEdge::Tau0, CellEdge::E0, CellEdge::E1, CellEdge::E2] {
                        run_one_cell(WakeSrc::Timeout, edge, op);
                        executed_cells += 1;
                        n_timeout += 1;
                    }
                }
                for op in OPS {
                    for edge in [CellEdge::Tau0Sp, CellEdge::E0, CellEdge::E1, CellEdge::E2] {
                        run_one_cell(WakeSrc::Spurious, edge, op);
                        executed_cells += 1;
                        n_spurious += 1;
                    }
                }

                assert_eq!(
                    executed_cells, 84,
                    "T-ZB6 总执行格数必须恰为 84（禁空转/漏格）"
                );
                assert_eq!(
                    (n_token, n_timeout, n_spurious),
                    (36, 24, 24),
                    "三源格账 36+24+24"
                );
            }
        }

        /// waiter backing Gate 外容量准备（审计 Gate CS 零分配裁决）7 项判别测试。
        /// 全部经 SettleGate/Condvar 回调门/原子簿记有界等待构造，禁 sleep 猜竞态。
        mod z_cap_spec {
            use super::*;

            fn new_probe_tagged_scheduler() -> (Arc<Scheduler>, usize) {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                let tag = NEXT_GATE_PROBE_TAG.fetch_add(1, AtomicOrd::Relaxed);
                assert!((tag as usize) < GATE_PROBE_TAG_SLOTS, "探针 tag 槽位充足");
                sched
                    .shared
                    .z_test
                    .gate_probe_tag
                    .store(tag, AtomicOrd::Relaxed);
                (sched, tag as usize)
            }

            fn tag_counts(tag: usize) -> (usize, usize) {
                (
                    GATE_CS_LOAD_ALLOC_BY_TAG[tag].load(AtomicOrd::Relaxed),
                    GATE_CS_LOAD_DEALLOC_BY_TAG[tag].load(AtomicOrd::Relaxed),
                )
            }

            fn assert_zero_tag_alloc(tag: usize, before: (usize, usize), label: &str) {
                let after = tag_counts(tag);
                assert_eq!(
                    after,
                    before,
                    "{label}: 负载 worker Gate CS 分配/释放计数增量必须为 0（实 Δalloc={}, Δdealloc={}）",
                    after.0.wrapping_sub(before.0),
                    after.1.wrapping_sub(before.1)
                );
            }

            fn spawn_owner_busy_on(
                sched: &Arc<Scheduler>,
                hold: &Arc<(Mutex<bool>, Condvar)>,
            ) -> WorkerHandle {
                let entered = Arc::new(AtomicBool::new(false));
                let (e2, hg) = (Arc::clone(&entered), Arc::clone(hold));
                sched
                    .after(Duration::ZERO, move || {
                        e2.store(true, AtomicOrd::SeqCst);
                        block_on_gate(&hg);
                    })
                    .unwrap()
                    .detach();
                let w = sched.spawn_worker();
                wait_until_z("owner 已入回调门持住", || {
                    entered.load(AtomicOrd::SeqCst) && sched.shared.gate_owner_id().is_some()
                });
                w
            }

            fn gate_len_cap(shared: &Shared) -> (usize, usize) {
                let g = lock_gate(&shared.gate);
                (g.waiters.len(), g.waiters.capacity())
            }

            /// 生成 1 个 worker 并等其确实落进 `waiters`（用于确定性填满容量）。
            fn spawn_and_wait_published(
                sched: &Arc<Scheduler>,
                pool: &mut Vec<WorkerHandle>,
            ) -> WorkerId {
                let before = sched.shared.gate_waiter_len();
                let h = sched.spawn_worker();
                let id = h.node.id;
                pool.push(h);
                {
                    let dl = Instant::now() + Duration::from_secs(3);
                    loop {
                        let ok = {
                            let g = lock_gate(&sched.shared.gate);
                            g.waiters.len() > before && g.waiters.iter().any(|n| n.id == id)
                        };
                        if ok {
                            break;
                        }
                        if Instant::now() >= dl {
                            let h = pool.last().unwrap();
                            let (wl, wc, own, own_arm, bak, w_ids) = {
                                let g = lock_gate(&sched.shared.gate);
                                (
                                    g.waiters.len(),
                                    g.waiters.capacity(),
                                    g.timer_owner.as_ref().map(|o| o.id),
                                    g.owner_armed,
                                    g.backup.as_ref().map(|b| b.id),
                                    g.waiters.iter().map(|n| n.id).collect::<Vec<_>>(),
                                )
                            };
                            panic!(
                                "新 worker 已发布进 waiters 超时: id={} before={} len={} cap={} owner={:?} owner_armed={} backup={:?} waiters={:?} w_role={:?} w_slot={:?} w_park={}",
                                id,
                                before,
                                wl,
                                wc,
                                own,
                                own_arm,
                                bak,
                                w_ids,
                                h.node.role(),
                                slot_of(&h.node),
                                h.node.park_state.load(AtomicOrd::Relaxed)
                            );
                        }
                        thread::sleep(Duration::from_millis(2));
                    }
                }
                id
            }

            fn fill_to_full_capacity(
                sched: &Arc<Scheduler>,
                pool: &mut Vec<WorkerHandle>,
            ) -> (usize, usize) {
                loop {
                    let (len, cap) = gate_len_cap(&sched.shared);
                    if len == cap && cap > 0 {
                        return (len, cap);
                    }
                    spawn_and_wait_published(sched, pool);
                }
            }

            /// 测试 1：从 capacity=0 发布首个 waiter（分配准备发生在 Gate 外）。
            #[test]
            fn z_cap_1_first_waiter_from_zero_capacity() {
                let (sched, tag) = new_probe_tagged_scheduler();
                let alloc0 = tag_counts(tag);
                let hold = cond_gate();
                let hold_guard = OpenOnDrop(Arc::clone(&hold));
                let w_owner = spawn_owner_busy_on(&sched, &hold);
                let (l0, c0) = gate_len_cap(&sched.shared);
                assert_eq!((l0, c0), (0, 0), "前置：初始 waiters 容量恰为 0");
                let installs0 = sched.shared.z_test.cap_installs.load(AtomicOrd::Relaxed);
                let prep0 = sched
                    .shared
                    .z_test
                    .cap_prepared_outside
                    .load(AtomicOrd::Relaxed);

                let wb = sched.spawn_worker();
                let b_id = wb.node.id;
                // owner 忙 ⇒ B 在 E1 当选 backup 前必须先经阶段 B 装好 backing 才能 push。
                wait_until_z("首个 waiter 发布且当选 E1 backup", || {
                    sched.shared.gate_backup_id() == Some(b_id)
                        && sched.shared.gate_waiter_len() == 1
                });
                assert_eq!(slot_of(&wb.node), Some(0));
                assert!(
                    sched.shared.z_test.cap_installs.load(AtomicOrd::Relaxed) > installs0,
                    "非空命中：从 capacity=0 确实发生了阶段 B 锁外 backing 安装"
                );
                assert!(
                    sched
                        .shared
                        .z_test
                        .cap_prepared_outside
                        .load(AtomicOrd::Relaxed)
                        > prep0
                );
                assert!(sched.shared.check_gate_invariants());
                assert_eq!(sched.shared.gate_owner_id(), Some(w_owner.node.id));

                // 第二个 waiter：已有 backup ⇒ 走 plain park 规则（角色规则保持）。
                let wc = sched.spawn_worker();
                let c_id = wc.node.id;
                wait_until_z("第二 waiter 按 plain 在表", || {
                    sched.shared.gate_waiter_len() == 2
                        && sched.shared.gate_snapshot_for_test().2.contains(&c_id)
                });
                assert_eq!(sched.shared.gate_backup_id(), Some(b_id));
                assert!(sched.shared.check_gate_invariants());

                open_gate(&hold);
                drop(hold_guard);
                assert_zero_tag_alloc(tag, alloc0, "z_cap_1 场景运行窗");
                let mut all = vec![w_owner, wb, wc];
                close_and_join_bounded(&mut all, &sched);
                assert_zero_tag_alloc(tag, alloc0, "z_cap_1 含退出交接后");
            }

            /// 测试 2：填满当前容量后再发布一个 ⇒ 强制 growth 路径，旧顺序/槽位/owner/backup 不变。
            #[test]
            fn z_cap_2_growth_boundary_preserves_order_slots_owner_backup() {
                let (sched, tag) = new_probe_tagged_scheduler();
                let alloc0 = tag_counts(tag);
                let hold = cond_gate();
                let hold_guard = OpenOnDrop(Arc::clone(&hold));
                let w_owner = spawn_owner_busy_on(&sched, &hold);
                let mut pool = vec![w_owner];
                let (len_full, cap_full) = fill_to_full_capacity(&sched, &mut pool);
                assert_eq!(len_full, cap_full, "前置：表恰满容量");
                assert!(cap_full >= 1);

                let (old_ids, owner0, backup0) = {
                    let g = lock_gate(&sched.shared.gate);
                    (
                        g.waiters.iter().map(|n| n.id).collect::<Vec<_>>(),
                        g.timer_owner.as_ref().map(|o| o.id),
                        g.backup.as_ref().map(|b| b.id),
                    )
                };
                let installs0 = sched.shared.z_test.cap_installs.load(AtomicOrd::Relaxed);

                let id_new = spawn_and_wait_published(&sched, &mut pool);
                assert!(
                    sched.shared.z_test.cap_installs.load(AtomicOrd::Relaxed) > installs0,
                    "非空命中：满容量后新增触发了 backing growth 安装"
                );
                {
                    let g = lock_gate(&sched.shared.gate);
                    assert!(g.waiters.capacity() > cap_full, "capacity 严格增长");
                    assert_eq!(g.waiters.len(), len_full + 1);
                    let now_ids: Vec<_> = g.waiters.iter().map(|n| n.id).collect();
                    assert_eq!(
                        &now_ids[..old_ids.len()],
                        &old_ids[..],
                        "既有节点顺序与身份原样保持"
                    );
                    assert_eq!(now_ids.last().copied(), Some(id_new));
                    for (i, n) in g.waiters.iter().enumerate() {
                        assert_eq!(slot_of(n), Some(i), "INV-SLOT 槽位一致");
                    }
                    assert_eq!(g.timer_owner.as_ref().map(|o| o.id), owner0, "owner 不变");
                    assert_eq!(g.backup.as_ref().map(|b| b.id), backup0, "backup 不变");
                }
                assert!(sched.shared.check_gate_invariants());
                assert_eq!(in_gate_cs_depth(), 0, "测试线程 Gate guard 深度归零");

                assert_zero_tag_alloc(tag, alloc0, "z_cap_2 场景运行窗");
                open_gate(&hold);
                drop(hold_guard);
                close_and_join_bounded(&mut pool, &sched);
                assert_zero_tag_alloc(tag, alloc0, "z_cap_2 含退出交接后");
            }

            /// 测试 3：并发准备竞争——P1 candidate 已备好停在闸外时，其它 publisher 扩容并再次填满；
            /// P1 重取 Gate 后必命中「candidate 不足 → unlock → drop → retry」分支并带计数断言。
            #[test]
            fn z_cap_3_concurrent_candidate_insufficient_retries() {
                let (sched, tag) = new_probe_tagged_scheduler();
                let alloc0 = tag_counts(tag);
                let prep_all0 = sched
                    .shared
                    .z_test
                    .cap_prepared_outside
                    .load(AtomicOrd::Relaxed);
                let retry_all0 = sched
                    .shared
                    .z_test
                    .cap_retry_insufficient
                    .load(AtomicOrd::Relaxed);
                let hold = cond_gate();
                let hold_guard = OpenOnDrop(Arc::clone(&hold));
                let w_owner = spawn_owner_busy_on(&sched, &hold);
                let mut pool = vec![w_owner];
                let (_, cap_full) = fill_to_full_capacity(&sched, &mut pool);

                let zt = &sched.shared.z_test;
                let retry0 = zt.cap_retry_insufficient.load(AtomicOrd::Relaxed);
                // P1 candidate 目标小容量 cap_full+1，且一次性停在阶段 B 重取 Gate 之前。
                zt.cap_target_override
                    .store(cap_full + 1, AtomicOrd::SeqCst);
                zt.cap_prep_once.store(true, AtomicOrd::SeqCst);
                pool.push(sched.spawn_worker()); // P1 将成为首个进阶段 B 的 worker 并被一次性闸停住
                let p1_node = Arc::clone(&pool.last().unwrap().node);
                assert!(
                    zt.cap_prep_dock.wait_entered(Duration::from_secs(3)),
                    "P1 停在阶段 B 闸外"
                );
                let cand_cap = zt.last_candidate_cap.load(AtomicOrd::Relaxed);
                assert!(cand_cap > 0);

                // P1 闸外等待期间（不持 Gate 锁）：让其它 publisher 增长容量并再次填满，
                // 直到 len == capacity 且 capacity >= cand_cap ⇒ P1 candidate 必然不足。
                let mut spawned_extra = 0usize;
                loop {
                    let (len, cap) = gate_len_cap(&sched.shared);
                    if len == cap && cap >= cand_cap {
                        break;
                    }
                    assert!(
                        spawned_extra < 128,
                        "确定性构造应在有界步数内再次填满更大容量"
                    );
                    spawn_and_wait_published(&sched, &mut pool);
                    spawned_extra += 1;
                }
                let (len2, cap2) = gate_len_cap(&sched.shared);
                assert_eq!(len2, cap2);
                assert!(
                    cap2 >= cand_cap && cap2 > cap_full,
                    "他人已扩到 ≥ candidate 的新满容量"
                );

                let prep_rel = zt.cap_prepared_outside.load(AtomicOrd::Relaxed);
                let retry_rel = zt.cap_retry_insufficient.load(AtomicOrd::Relaxed);
                let inst_rel = zt.cap_installs.load(AtomicOrd::Relaxed);
                zt.cap_prep_dock.release(); // 先放行 P1
                // 等待谓词只等「P1 落槽入表」这一物理事实；重试/重新制备/容量正确性全部由下方独立强断言裁决，
                // 避免把计数器条件混进等待谓词而把「漏计数但误安装」变体掩盖成 3s 泛超时。
                wait_until_z("P1 完成容量处理后成功入表", || {
                    slot_of(&p1_node).is_some()
                        && sched
                            .shared
                            .gate_snapshot_for_test()
                            .2
                            .contains(&p1_node.id)
                });
                // 优先判 Gate CS 内真实分配计数器（若不足 candidate 落入安装，append 在 Gate CS 内隐式扩容立即命中）。
                assert_zero_tag_alloc(tag, alloc0, "z_cap_3 P1 入表后 Gate CS 零分配");
                assert!(
                    zt.cap_retry_insufficient.load(AtomicOrd::Relaxed) > retry0,
                    "非空命中：candidate 不足 unlock→drop→retry 分支命中计数 >0（实增 {}）",
                    zt.cap_retry_insufficient.load(AtomicOrd::Relaxed) - retry0
                );
                assert_eq!(
                    zt.cap_drop_probe_fail.load(AtomicOrd::Relaxed),
                    0,
                    "被丢弃的旧/candidate Vec 全部在 Gate 锁外析构"
                );
                assert_eq!(
                    sched
                        .shared
                        .gate_snapshot_for_test()
                        .2
                        .iter()
                        .filter(|&&id| id == p1_node.id)
                        .count(),
                    1,
                    "P1 在 waiters 中恰一槽（无重复）"
                );
                // 加固 REQ2 判别：除计数器外，证明「不足 candidate 未装入 + 解锁丢弃后重新分配新 candidate」。
                let d_retry = zt
                    .cap_retry_insufficient
                    .load(AtomicOrd::Relaxed)
                    .wrapping_sub(retry_rel);
                let d_prep = zt
                    .cap_prepared_outside
                    .load(AtomicOrd::Relaxed)
                    .wrapping_sub(prep_rel);
                let d_inst = zt
                    .cap_installs
                    .load(AtomicOrd::Relaxed)
                    .wrapping_sub(inst_rel);
                assert!(d_retry >= 1, "非空命中：本窗口确实发生 ≥1 次不足重试");
                assert!(
                    d_inst >= 1,
                    "非空命中：重试后确有新 candidate 成功安装（Δinst={}）",
                    d_inst
                );
                // 放行后窗口：每次 retry 都必须重新 loop 执行一次真实 try_reserve_exact（首个 candidate 已在放行前备好计入 prep_rel）。
                assert!(
                    d_prep >= d_retry,
                    "放行后每次不足 retry 都必须重新备新 candidate：Δprepared_outside({}) ≥ Δretry({})",
                    d_prep,
                    d_retry
                );
                // 完整窗口（含首个 candidate 制备，起点在 P1 制备前）：总制备数 ≥ 总重试数 + 1（首候选 + 每次 retry 各 1 次新制备）。
                let all_prep = zt
                    .cap_prepared_outside
                    .load(AtomicOrd::Relaxed)
                    .wrapping_sub(prep_all0);
                let all_retry = zt
                    .cap_retry_insufficient
                    .load(AtomicOrd::Relaxed)
                    .wrapping_sub(retry_all0);
                assert!(
                    all_prep > all_retry,
                    "完整制备→不足丢弃→重新制备周期：Δprepared_outside({}) 必须 ≥ Δretry({}) + 1",
                    all_prep,
                    all_retry
                );
                let last_inst_cap = zt.last_installed_candidate_cap.load(AtomicOrd::Relaxed);
                assert_ne!(
                    last_inst_cap, cand_cap,
                    "被强制的不充分小容量 candidate（cap={}）绝不得出现在安装结果里",
                    cand_cap
                );
                assert!(
                    last_inst_cap > cap2,
                    "装入 backing 容量必须 ≥ 重验证时 needed = len+1（实 {} vs needed {}）",
                    last_inst_cap,
                    cap2 + 1
                );
                assert_eq!(sched.shared.gate_owner_id(), Some(pool[0].node.id));
                assert!(sched.shared.check_gate_invariants());
                assert_eq!(in_gate_cs_depth(), 0);
                assert_zero_tag_alloc(tag, alloc0, "z_cap_3 场景运行窗");

                open_gate(&hold);
                drop(hold_guard);
                close_and_join_bounded(&mut pool, &sched);
                assert_zero_tag_alloc(tag, alloc0, "z_cap_3 含退出交接后");
            }

            /// 测试 4：candidate 准备期间并发 stop 与 close ⇒ 重入 Gate 后按当前身份退出交接，
            /// 不沿用旧 StateStep/角色、不对已退出/关闸后的 worker 发布（未采用 candidate 锁外 drop）。
            #[test]
            fn z_cap_4_revalidation_stop_and_close_during_prep() {
                // 子场景 A：candidate 停靠期间对目标 worker 做 stop
                {
                    let (sched, tag) = new_probe_tagged_scheduler();
                    let alloc0 = tag_counts(tag);
                    let hold = cond_gate();
                    let hold_guard = OpenOnDrop(Arc::clone(&hold));
                    let w_owner = spawn_owner_busy_on(&sched, &hold);
                    let mut pool = vec![w_owner];
                    fill_to_full_capacity(&sched, &mut pool);
                    let zt = &sched.shared.z_test;
                    let skips0 = zt.cap_spare_skips.load(AtomicOrd::Relaxed);

                    zt.cap_prep_once.store(true, AtomicOrd::SeqCst);
                    let wt = sched.spawn_worker();
                    let target_node = Arc::clone(&wt.node);
                    pool.push(wt);
                    assert!(
                        zt.cap_prep_dock.wait_entered(Duration::from_secs(3)),
                        "停在 candidate 备妥后"
                    );
                    // W 持 candidate 在 SettleGate 上（无 Gate 锁）⇒ 主线程可安全执行 stop。
                    stop_worker_node(&sched.shared, &target_node);
                    zt.cap_prep_dock.release(); // 先放行

                    let jh = pool.last_mut().unwrap().thread.take().unwrap();
                    join_bounded(jh, Duration::from_secs(4), "stop 重验证后 worker 正常退出");
                    assert_eq!(
                        target_node.role(),
                        Role::Exited,
                        "重入走退出交接而非 publish"
                    );
                    assert!(
                        !sched
                            .shared
                            .gate_snapshot_for_test()
                            .2
                            .contains(&target_node.id),
                        "未对退出者发布"
                    );
                    assert!(
                        zt.cap_spare_skips.load(AtomicOrd::Relaxed) > skips0,
                        "非空命中：阶段 B 未采用 candidate 分支"
                    );
                    assert_eq!(zt.cap_drop_probe_fail.load(AtomicOrd::Relaxed), 0);
                    assert!(sched.shared.check_gate_invariants());
                    assert_zero_tag_alloc(tag, alloc0, "z_cap_4A 场景运行窗");
                    open_gate(&hold);
                    drop(hold_guard);
                    close_and_join_bounded(&mut pool, &sched);
                    assert_zero_tag_alloc(tag, alloc0, "z_cap_4A 含退出交接后");
                }

                // 子场景 B：candidate 停靠期间 close（closed_g 先发布 ⇒ 重入后走退出而非发布）
                {
                    let (sched, tag) = new_probe_tagged_scheduler();
                    let alloc0 = tag_counts(tag);
                    let hold = cond_gate();
                    let hold_guard = OpenOnDrop(Arc::clone(&hold));
                    let w_owner = spawn_owner_busy_on(&sched, &hold);
                    let mut pool = vec![w_owner];
                    fill_to_full_capacity(&sched, &mut pool);
                    let zt = &sched.shared.z_test;
                    let skips0 = zt.cap_spare_skips.load(AtomicOrd::Relaxed);

                    zt.cap_prep_once.store(true, AtomicOrd::SeqCst);
                    let wt = sched.spawn_worker();
                    let target_node = Arc::clone(&wt.node);
                    pool.push(wt);
                    assert!(
                        zt.cap_prep_dock.wait_entered(Duration::from_secs(3)),
                        "停在 candidate 备妥后"
                    );
                    sched.close(); // close 不取被停 worker 的锁（worker 在 cap_prep_dock 上无 Gate 锁）
                    zt.cap_prep_dock.release();

                    let jh = pool.last_mut().unwrap().thread.take().unwrap();
                    join_bounded(jh, Duration::from_secs(4), "close 重验证后 worker 正常退出");
                    assert_eq!(target_node.role(), Role::Exited, "close 后重入走退出交接");
                    assert!(
                        zt.cap_spare_skips.load(AtomicOrd::Relaxed) > skips0,
                        "非空命中：close 下 candidate 未采用且锁外释放"
                    );
                    assert_eq!(zt.cap_drop_probe_fail.load(AtomicOrd::Relaxed), 0);
                    assert_zero_tag_alloc(tag, alloc0, "z_cap_4B 场景运行窗");
                    open_gate(&hold);
                    drop(hold_guard);
                    close_and_join_bounded(&mut pool, &sched);
                    assert_zero_tag_alloc(tag, alloc0, "z_cap_4B 含退出交接后");
                }
            }

            /// 测试 5：锁外释放 —— 交换出的旧 backing Vec、未采用 candidate、不足重试 candidate
            /// 全部经 Drop 探针（Drop 内 `gate.try_lock()` 非阻塞检测）确认在 Gate 锁外析构。
            #[test]
            fn z_cap_5_old_and_candidate_drops_happen_outside_gate() {
                let (sched, tag) = new_probe_tagged_scheduler();
                let alloc0 = tag_counts(tag);
                let hold = cond_gate();
                let hold_guard = OpenOnDrop(Arc::clone(&hold));
                let w_owner = spawn_owner_busy_on(&sched, &hold);
                let mut pool = vec![w_owner];
                let zt = &sched.shared.z_test;

                let (ok0, fail0, ins0, sk0, rt0) = (
                    zt.cap_drop_probe_ok.load(AtomicOrd::Relaxed),
                    zt.cap_drop_probe_fail.load(AtomicOrd::Relaxed),
                    zt.cap_installs.load(AtomicOrd::Relaxed),
                    zt.cap_spare_skips.load(AtomicOrd::Relaxed),
                    zt.cap_retry_insufficient.load(AtomicOrd::Relaxed),
                );

                // 多轮填满→增长，积累至少 3 次旧 Vec 交换释放。
                for _ in 0..3 {
                    fill_to_full_capacity(&sched, &mut pool);
                    spawn_and_wait_published(&sched, &mut pool);
                }

                // 构造一次「candidate 已备好但他人已扩出 spare ⇒ 未采用 candidate 锁外释放」：
                fill_to_full_capacity(&sched, &mut pool);
                zt.cap_prep_once.store(true, AtomicOrd::SeqCst);
                pool.push(sched.spawn_worker());
                assert!(zt.cap_prep_dock.wait_entered(Duration::from_secs(3)));
                // 在 P1 闸外停靠时让另一个 worker 完成新一轮更大 backing 安装并留出 spare 槽：
                // 直接经正常 spawn 一个新 worker（它会走自己的阶段 B 扩容并在装入后占 1 槽，
                // 其新 backing 容量 > 装入前 len+1 ⇒ 安装后仍有 spare 槽）。
                spawn_and_wait_published(&sched, &mut pool);
                let (l_now, c_now) = gate_len_cap(&sched.shared);
                assert!(
                    l_now < c_now,
                    "另一 worker 安装后已有 spare 槽供 P1 跳过安装"
                );
                zt.cap_prep_dock.release();
                wait_until_z("P1 观察到他人 spare 后按正常流程入表", || {
                    let ids = sched.shared.gate_snapshot_for_test().2;
                    ids.len() == sched.shared.gate_waiter_len()
                });
                // 等待 P1 的未采用分支计数落账（P1 可能走 spare_skips 或不足 retry，两者都经锁外 drop）。
                wait_until_z("P1 完成自身入表", || {
                    sched.shared.gate_snapshot_for_test().2.len() == pool.len() - 1
                });

                let (ok1, fail1, ins1, sk1, rt1) = (
                    zt.cap_drop_probe_ok.load(AtomicOrd::Relaxed),
                    zt.cap_drop_probe_fail.load(AtomicOrd::Relaxed),
                    zt.cap_installs.load(AtomicOrd::Relaxed),
                    zt.cap_spare_skips.load(AtomicOrd::Relaxed),
                    zt.cap_retry_insufficient.load(AtomicOrd::Relaxed),
                );
                assert!(
                    ins1 - ins0 >= 3,
                    "非空命中：至少 3 次 backing 交换安装（实 {}）",
                    ins1 - ins0
                );
                assert_eq!(fail1, fail0, "锁内 drop（try_lock WouldBlock）次数必须为 0");
                assert_eq!(
                    ok1 - ok0,
                    (ins1 - ins0) + (sk1 - sk0) + (rt1 - rt0),
                    "每次旧 Vec 交换或每次未采用/重试 candidate 都恰在 Gate 锁外经 Drop 探针释放一次"
                );
                assert!(
                    ok1 - ok0 >= 4,
                    "Drop 探针非空命中总数 ≥4（实 {}）",
                    ok1 - ok0
                );
                assert!(sched.shared.check_gate_invariants());
                assert_zero_tag_alloc(tag, alloc0, "z_cap_5 场景运行窗");

                open_gate(&hold);
                drop(hold_guard);
                close_and_join_bounded(&mut pool, &sched);
                assert_zero_tag_alloc(tag, alloc0, "z_cap_5 含退出交接后");
            }

            /// 测试 6：容量不变量 —— 顺序跨 ≥4 次几何倍增边界 + 并发多 worker 竞争发布，
            /// 全程 `wait_slot` / INV-SLOT / `len ≤ capacity` / 无重复槽，命中计数非空。
            #[test]
            fn z_cap_6_capacity_invariant_multi_growth_and_concurrent_retry() {
                let (sched, tag) = new_probe_tagged_scheduler();
                let alloc0 = tag_counts(tag);
                let hold = cond_gate();
                let hold_guard = OpenOnDrop(Arc::clone(&hold));
                let w_owner = spawn_owner_busy_on(&sched, &hold);
                let mut pool = vec![w_owner];
                let mut caps_seen = Vec::new();
                caps_seen.push(0usize);
                let mut jumps = 0usize;

                // 顺序逐 worker 发布并记录 capacity 跃迁：直到跨越 ≥4 次倍增边界。
                for _ in 0..64 {
                    let prev_cap = *caps_seen.last().unwrap();
                    let prev_len = sched.shared.gate_waiter_len();
                    let h = sched.spawn_worker();
                    pool.push(h);
                    wait_until_z(
                        "新 worker 落表（在表或执行即完成发布）",
                        || sched.shared.gate_waiter_len() > prev_len,
                    );
                    let (_, now_cap) = gate_len_cap(&sched.shared);
                    if now_cap > prev_cap {
                        caps_seen.push(now_cap);
                        jumps += 1;
                    }
                    if jumps >= 4 {
                        break;
                    }
                }
                assert!(
                    jumps >= 4,
                    "非空命中：跨 ≥4 次 capacity 倍增边界（实 {} 次，序列 {:?}）",
                    jumps,
                    caps_seen
                );
                let seq_workers = pool.len() - 1;

                // 并发波：2 个外部线程并发 spawn 24 个 worker，同时触发阶段 B 竞争准备/安装。
                let next_n = Arc::new(AtomicUsize::new(0));
                let handles = Arc::new(std::sync::Mutex::new(Vec::<WorkerHandle>::new()));
                let mut ts = Vec::new();
                for _ in 0..2 {
                    let sc = Arc::clone(&sched);
                    let nn = Arc::clone(&next_n);
                    let hp = Arc::clone(&handles);
                    ts.push(thread::spawn(move || {
                        loop {
                            let k = nn.fetch_add(1, AtomicOrd::SeqCst);
                            if k >= 24 {
                                break;
                            }
                            let w = sc.spawn_worker();
                            hp.lock().unwrap_or_else(PoisonError::into_inner).push(w);
                        }
                    }));
                }
                for t in ts {
                    t.join().unwrap();
                }
                let mut extra = Arc::try_unwrap(handles)
                    .unwrap_or_else(|_| panic!("handles Arc 应唯一持有"))
                    .into_inner()
                    .unwrap();
                pool.append(&mut extra);

                let expected_idle = seq_workers + 24;
                // 堆中无任务且 A 始终持回调门：全部非 owner worker 稳态都在 waiters 表内（恰 pool.len()-1 个）。
                wait_until_z("全部并发 worker 稳态落入 waiters 表", || {
                    sched.shared.gate_waiter_len() == expected_idle
                });
                assert_eq!(
                    sched.shared.gate_owner_id(),
                    Some(pool[0].node.id),
                    "唯一 owner 保持 A"
                );
                assert!(sched.shared.check_gate_invariants());
                assert_eq!(in_gate_cs_depth(), 0);
                assert_zero_tag_alloc(tag, alloc0, "z_cap_6 场景运行窗");

                open_gate(&hold);
                drop(hold_guard);
                close_and_join_bounded(&mut pool, &sched);
                assert_zero_tag_alloc(tag, alloc0, "z_cap_6 含退出交接后");
            }

            /// 测试 7：注入真实 `try_reserve_exact` CapacityOverflow（target=usize::MAX）⇒
            /// Gate 外静态字面量 panic → L3 → P6′ 交接 → `resume_unwind` 原 payload 可经 join 观察。
            #[test]
            fn z_cap_7_reserve_capacity_overflow_l3_handoff_original_payload() {
                // 直测真实 try_reserve_exact 在极端 target 下的 Err（不耗尽真实内存）。
                assert!(
                    Vec::<Arc<WorkerNode>>::new()
                        .try_reserve_exact(usize::MAX)
                        .is_err()
                );

                let (sched, tag) = new_probe_tagged_scheduler();
                let alloc0 = tag_counts(tag);
                sched
                    .after(Duration::from_secs(60), || {})
                    .unwrap()
                    .detach();
                // 先确定性落位 timer_owner（owner 不在 waiters 表内；否则冷启动并发首个线程可能自任 owner 导致 fill 假设失效）。
                let mut ws = vec![sched.spawn_worker()];
                wait_until_z("timer_owner 已确定落位", || {
                    sched.shared.gate_owner_id().is_some()
                });
                ws.push(sched.spawn_worker());
                fill_to_full_capacity(&sched, &mut ws);
                let zt = &sched.shared.z_test;
                let p6_0 = zt.p6_exit_handoff_total.load(AtomicOrd::Relaxed);
                let l3_0 = zt.l3_enter_cnt.load(AtomicOrd::Relaxed);
                let panics0 = sched.panic_count();

                zt.reserve_overflow_inject.store(true, AtomicOrd::SeqCst);
                let wf = sched.spawn_worker();
                let fail_id = wf.node.id;
                let node_ref = Arc::clone(&wf.node);
                ws.push(wf);
                let jh = ws.last_mut().unwrap().thread.take().unwrap();
                let (tx, rx) = mpsc::channel();
                thread::spawn(move || {
                    let _ = tx.send(jh.join());
                });
                let joined = match rx.recv_timeout(Duration::from_secs(5)) {
                    Ok(j) => j,
                    Err(e) => {
                        let g = lock_gate(&sched.shared.gate);
                        panic!(
                            "容量溢出 worker 超时 {:?}: l3_cnt={} p6_cnt={} hdone={} wf_role={:?} timer_owner={:?} backup={:?} waiters_len={} cap={} gen={}",
                            e,
                            zt.l3_enter_cnt.load(AtomicOrd::Relaxed),
                            zt.p6_exit_handoff_total.load(AtomicOrd::Relaxed),
                            zt.handoff_done_before_unwind.load(AtomicOrd::Relaxed),
                            node_ref.role(),
                            g.timer_owner.as_ref().map(|o| o.id),
                            g.backup.as_ref().map(|b| b.id),
                            g.waiters.len(),
                            g.waiters.capacity(),
                            g.generation
                        );
                    }
                };
                let payload = joined.expect_err("失败必须经 L3 resume_unwind 以 Err 传出");
                let msg = payload
                    .downcast_ref::<&'static str>()
                    .map(|s| (*s).to_owned())
                    .or_else(|| payload.downcast_ref::<String>().cloned())
                    .expect("payload 为静态字面量/字符串");

                assert_eq!(
                    msg,
                    "scheduler waiter backing try_reserve_exact failed (CapacityOverflow/AllocError)",
                    "原失败 payload 原样传出（禁替换）"
                );
                assert_eq!(
                    zt.p6_exit_handoff_total.load(AtomicOrd::Relaxed),
                    p6_0 + 1,
                    "死前 P6′ 交接已完成"
                );
                assert_eq!(
                    zt.l3_enter_cnt.load(AtomicOrd::Relaxed),
                    l3_0 + 1,
                    "走 L3 捕获路径"
                );
                assert_eq!(sched.panic_count(), panics0, "L3 不增 panic_count");
                assert!(zt.handoff_done_before_unwind.load(AtomicOrd::Relaxed));
                let (o, b, wids, ok, _) = sched.shared.gate_snapshot_for_test();
                assert_ne!(o, Some(fail_id));
                assert_ne!(b, Some(fail_id));
                assert!(
                    !wids.contains(&fail_id) && ok && slot_of(&node_ref).is_none(),
                    "名册/槽位无残留"
                );
                assert!(sched.shared.check_gate_invariants());
                assert!(
                    !zt.reserve_overflow_inject.load(AtomicOrd::SeqCst),
                    "一次性注入已被消费"
                );
                assert_zero_tag_alloc(tag, alloc0, "z_cap_7 场景运行窗");

                close_and_join_bounded(&mut ws, &sched);
            }

            /// 测试 8：Gate CS 全局分配/释放探针——①手验灵敏度自证（独立手动计数器）；
            /// ②真实协议混合负载（多次倍增 + 取消墓碑 + reclaim + 到期执行 + close 退出交接）
            /// 下 worker Gate CS 的 `alloc`/`realloc`/`dealloc` 增量严格为 0。
            #[test]
            fn z_cap_8_gate_cs_zero_alloc_dealloc_probe() {
                let (sched, tag) = new_probe_tagged_scheduler();

                // ① 灵敏度自证（主线程手动计数器，物理隔离负载计数面）：
                // armed 后主线程手动 lock_gate 并在持锁内创建+析构 128 字节 Vec ⇒ manual alloc/dealloc 严格增。
                let (ma0, md0) = (
                    GATE_CS_MANUAL_ALLOC_COUNT.load(AtomicOrd::Relaxed),
                    GATE_CS_MANUAL_DEALLOC_COUNT.load(AtomicOrd::Relaxed),
                );
                with_gate_alloc_probe_armed_for_current_thread(|| {
                    let g = lock_gate(&sched.shared.gate);
                    {
                        let v = Vec::<u8>::with_capacity(128);
                        assert!(v.capacity() >= 128);
                    } // v 在 g 仍持有时 drop ⇒ dealloc 也在 Gate CS 内发生
                    drop(g);
                });
                let (ma1, md1) = (
                    GATE_CS_MANUAL_ALLOC_COUNT.load(AtomicOrd::Relaxed),
                    GATE_CS_MANUAL_DEALLOC_COUNT.load(AtomicOrd::Relaxed),
                );
                assert!(
                    ma1 > ma0,
                    "手动自证：armed 时 Gate CS 内 alloc 计数严格增（Δ={}）",
                    ma1 - ma0
                );
                assert!(
                    md1 > md0,
                    "手动自证：armed 时 Gate CS 内 dealloc 计数严格增（Δ={}）",
                    md1 - md0
                );

                // 未 armed 同操作计数严格不增（主线程独占 manual 计数器 ⇒ 精确 == 0，并行不误报）。
                with_gate_alloc_probe_armed_for_current_thread(|| {});
                let (ma2, md2) = (
                    GATE_CS_MANUAL_ALLOC_COUNT.load(AtomicOrd::Relaxed),
                    GATE_CS_MANUAL_DEALLOC_COUNT.load(AtomicOrd::Relaxed),
                );
                {
                    let g = lock_gate(&sched.shared.gate);
                    {
                        let v = Vec::<u8>::with_capacity(256);
                        assert!(v.capacity() >= 256);
                    }
                    drop(g);
                }
                assert_eq!(
                    (
                        GATE_CS_MANUAL_ALLOC_COUNT.load(AtomicOrd::Relaxed),
                        GATE_CS_MANUAL_DEALLOC_COUNT.load(AtomicOrd::Relaxed)
                    ),
                    (ma2, md2),
                    "未 armed 时锁内分配/释放绝不计入 manual 计数器"
                );

                // ② 真实协议混合负载零分配核验（tag 专属负载计数面）：
                let mut pool = Vec::new();
                for _ in 0..6 {
                    pool.push(sched.spawn_worker());
                }
                // 负载窗：跨多次容量倍增（18 个即刻到期任务触发 owner handoff / 重 publish），
                // 外加 40 个远未来 timer 取消一半制造墓碑 → reclaim 扫描回收，再两轮短 timer 到期执行。
                let load_alloc0 = GATE_CS_LOAD_ALLOC_BY_TAG[tag].load(AtomicOrd::Relaxed);
                let load_dealloc0 = GATE_CS_LOAD_DEALLOC_BY_TAG[tag].load(AtomicOrd::Relaxed);
                let fired = Arc::new(AtomicUsize::new(0));
                for _ in 0..18 {
                    let f = Arc::clone(&fired);
                    sched
                        .after(Duration::ZERO, move || {
                            f.fetch_add(1, AtomicOrd::SeqCst);
                        })
                        .unwrap()
                        .detach();
                }
                wait_until_z("首批 18 任务全部被 worker 执行", || {
                    fired.load(AtomicOrd::SeqCst) == 18
                });

                let mut far_handles = Vec::new();
                for _ in 0..40 {
                    far_handles.push(sched.try_after(Duration::from_secs(120), || {}).unwrap());
                }
                let mut cancelled_count = 0usize;
                for (i, h) in far_handles.into_iter().enumerate() {
                    if i % 2 == 0 {
                        h.cancel();
                        cancelled_count += 1;
                    } else {
                        h.detach();
                    }
                }
                assert_eq!(cancelled_count, 20);
                // 触发后续到期事件让 worker 唤醒推进 reclaim/扫描；有界轮询簿记进度（禁裸 sleep）。
                for _round in 0..2 {
                    let base = fired.load(AtomicOrd::SeqCst);
                    for _ in 0..8 {
                        let extra = Arc::clone(&fired);
                        sched
                            .try_after(Duration::from_millis(15), move || {
                                extra.fetch_add(1, AtomicOrd::SeqCst);
                            })
                            .unwrap()
                            .detach();
                    }
                    let expect_fired = base + 8;
                    wait_until_z("短周期 timer 批次完成点火", || {
                        fired.load(AtomicOrd::SeqCst) >= expect_fired
                    });
                }
                let cap_before_close = gate_len_cap(&sched.shared).1;
                assert!(
                    cap_before_close > 0,
                    "非空命中：负载过程 waiters 容量经历过阶段 B 分配"
                );

                sched.close();
                let mut handles: Vec<_> = pool
                    .into_iter()
                    .map(|mut w| w.thread.take().unwrap())
                    .collect();
                for (i, jh) in handles.drain(..).enumerate() {
                    join_bounded(
                        jh,
                        Duration::from_secs(4),
                        format!("worker {i} close 退出").as_str(),
                    );
                }
                assert_eq!(
                    GATE_CS_LOAD_ALLOC_BY_TAG[tag].load(AtomicOrd::Relaxed),
                    load_alloc0,
                    "混合负载 + 退出交接全程 worker Gate CS alloc/realloc 计数必须零增量"
                );
                assert_eq!(
                    GATE_CS_LOAD_DEALLOC_BY_TAG[tag].load(AtomicOrd::Relaxed),
                    load_dealloc0,
                    "混合负载 + 退出交接全程 worker Gate CS dealloc 计数必须零增量"
                );
            }

            /// 测试 9：针对 cargo-mutants 首轮报告的 `prepare_waiter_spare` 7 个布尔/比较边界 missed
            /// 逐一给出确定性判别（快照四支 OR 独立真值、阶段 B 重入的「已占槽」支与 `<`/`<=` 临界支）。
            #[test]
            fn z_cap_9_stage_b_guard_clauses_exact() {
                // 主线程手工夹具：按真实 push 填满自然容量返回 keeper 强引用（无后台 worker 线程参与夹具写表）。
                fn push_fixture_nodes(shared: &Shared, n: usize, keep: &mut Vec<Arc<WorkerNode>>) {
                    let mut g = lock_gate(&shared.gate);
                    for _ in 0..n {
                        let id = shared.next_worker_id.fetch_add(1, AtomicOrd::Relaxed);
                        let node = Arc::new(WorkerNode::new(id));
                        node.wait_slot.store(g.waiters.len(), AtomicOrd::Relaxed);
                        g.waiters.push(Arc::clone(&node));
                        keep.push(node);
                    }
                }

                // S1 (2396 `||`→`&&`)：快照时「node 已在表」(A 真) 且 closed_g=false(B 假)、stop=false(C 假)、满表(D 假)。
                // 原码第一支即 return（不制备 candidate）；变异要求 A&&B 同时真才不返回 ⇒ 多制备一次。
                {
                    let (sched, _) = new_probe_tagged_scheduler();
                    let mut keep = Vec::new();
                    push_fixture_nodes(&sched.shared, 4, &mut keep);
                    assert_eq!(gate_len_cap(&sched.shared).0, gate_len_cap(&sched.shared).1);
                    let target = Arc::clone(&keep[0]); // 已在表 slot 0
                    let prep0 = sched
                        .shared
                        .z_test
                        .cap_prepared_outside
                        .load(AtomicOrd::Relaxed);
                    let inst0 = sched.shared.z_test.cap_installs.load(AtomicOrd::Relaxed);
                    prepare_waiter_spare(&sched.shared, &target);
                    assert_eq!(
                        sched
                            .shared
                            .z_test
                            .cap_prepared_outside
                            .load(AtomicOrd::Relaxed),
                        prep0,
                        "S1: node 已在表快照必须立即返回，不做 candidate 制备"
                    );
                    assert_eq!(
                        sched.shared.z_test.cap_installs.load(AtomicOrd::Relaxed),
                        inst0
                    );
                }

                // S2 (2397 `||`→`&&`)：快照时 closed_g=true(B 真) 且 stop=false(C 假)、node 不在表(A 假)、满表(D 假)。
                {
                    let (sched, _) = new_probe_tagged_scheduler();
                    let mut keep = Vec::new();
                    push_fixture_nodes(&sched.shared, 4, &mut keep);
                    let target = Arc::new(WorkerNode::new(90001));
                    {
                        let mut g = lock_gate(&sched.shared.gate);
                        g.closed_g = true;
                    }
                    let prep0 = sched
                        .shared
                        .z_test
                        .cap_prepared_outside
                        .load(AtomicOrd::Relaxed);
                    prepare_waiter_spare(&sched.shared, &target);
                    assert_eq!(
                        sched
                            .shared
                            .z_test
                            .cap_prepared_outside
                            .load(AtomicOrd::Relaxed),
                        prep0,
                        "S2: closed_g=true 快照必须立即返回，不做 candidate 制备"
                    );
                }

                // S3 (2398:17 `||`→`&&`)：快照时 node.stop=true(C 真) 且满表(D 假)、node 不在表(A 假)、closed=false(B 假)。
                {
                    let (sched, _) = new_probe_tagged_scheduler();
                    let mut keep = Vec::new();
                    push_fixture_nodes(&sched.shared, 4, &mut keep);
                    let target = Arc::new(WorkerNode::new(90002));
                    target.stop.store(true, AtomicOrd::SeqCst);
                    let prep0 = sched
                        .shared
                        .z_test
                        .cap_prepared_outside
                        .load(AtomicOrd::Relaxed);
                    prepare_waiter_spare(&sched.shared, &target);
                    assert_eq!(
                        sched
                            .shared
                            .z_test
                            .cap_prepared_outside
                            .load(AtomicOrd::Relaxed),
                        prep0,
                        "S3: node.stop=true 快照必须立即返回，不做 candidate 制备"
                    );
                }

                // S4 (2398:36 `<`→`>` 快照支)：已有 spare（len < cap）、node 不在表、open、未 stop ⇒ 快照直接返回。
                {
                    let (sched, _) = new_probe_tagged_scheduler();
                    let mut keep = Vec::new();
                    push_fixture_nodes(&sched.shared, 1, &mut keep); // len=1 < cap=4
                    let (l, c) = gate_len_cap(&sched.shared);
                    assert!(l < c);
                    let target = Arc::new(WorkerNode::new(90003));
                    let prep0 = sched
                        .shared
                        .z_test
                        .cap_prepared_outside
                        .load(AtomicOrd::Relaxed);
                    let sk0 = sched.shared.z_test.cap_spare_skips.load(AtomicOrd::Relaxed);
                    prepare_waiter_spare(&sched.shared, &target);
                    assert_eq!(
                        sched
                            .shared
                            .z_test
                            .cap_prepared_outside
                            .load(AtomicOrd::Relaxed),
                        prep0,
                        "S4: 已有 spare 时快照即应返回，不得多做 candidate 制备/跳过流程"
                    );
                    assert_eq!(
                        sched.shared.z_test.cap_spare_skips.load(AtomicOrd::Relaxed),
                        sk0
                    );
                }

                // S_exact (2484:37 `<`→`<=` 临界支)：candidate.capacity() == needed == len+1 恰好够装 ⇒
                // 原码当次直接安装（0 次 retry、1 次制备）；变异 `<=` 会把恰好相等误判不足多退一次循环。
                {
                    let (sched, _) = new_probe_tagged_scheduler();
                    let mut keep = Vec::new();
                    push_fixture_nodes(&sched.shared, 4, &mut keep); // 满表 len=4 == cap=4 ⇒ needed=len+1=5
                    let (l, c) = gate_len_cap(&sched.shared);
                    assert_eq!(l, c, "前置：快照满表才进入 candidate 制备");
                    let needed = l + 1;
                    sched
                        .shared
                        .z_test
                        .cap_target_override
                        .store(needed, AtomicOrd::SeqCst);
                    let target = Arc::new(WorkerNode::new(90004));
                    let prep0 = sched
                        .shared
                        .z_test
                        .cap_prepared_outside
                        .load(AtomicOrd::Relaxed);
                    let rt0 = sched
                        .shared
                        .z_test
                        .cap_retry_insufficient
                        .load(AtomicOrd::Relaxed);
                    let inst0 = sched.shared.z_test.cap_installs.load(AtomicOrd::Relaxed);
                    prepare_waiter_spare(&sched.shared, &target);
                    assert_eq!(
                        sched
                            .shared
                            .z_test
                            .cap_retry_insufficient
                            .load(AtomicOrd::Relaxed),
                        rt0,
                        "恰好容量 == needed 不是不足，绝不允许 retry"
                    );
                    assert_eq!(
                        sched
                            .shared
                            .z_test
                            .cap_prepared_outside
                            .load(AtomicOrd::Relaxed),
                        prep0 + 1,
                        "恰好容量候选一次制备即安装，不重做第二次 try_reserve_exact"
                    );
                    assert_eq!(
                        sched.shared.z_test.cap_installs.load(AtomicOrd::Relaxed),
                        inst0 + 1
                    );
                    assert_eq!(
                        sched
                            .shared
                            .z_test
                            .last_installed_candidate_cap
                            .load(AtomicOrd::Relaxed),
                        needed
                    );
                }

                // S5 (2464:17 阶段 B 重入 `slot_of` 支 `||`→`&&`)：裸测试线程仅同步执行 `prepare_waiter_spare`（不跑调度循环），
                // 停靠期间主线程夹具在满表中给该 node 原位换入槽位（纯哑节点，无真实 worker 被挤出 sleep 失 unpark）。
                {
                    let (sched, _) = new_probe_tagged_scheduler();
                    let mut keep = Vec::new();
                    push_fixture_nodes(&sched.shared, 4, &mut keep); // 满 (4,4) 纯哑节点
                    let zt = &sched.shared.z_test;
                    zt.cap_prep_once.store(true, AtomicOrd::SeqCst);
                    let p1_node = Arc::new(WorkerNode::new(90100));
                    let (sh2, n2) = (Arc::clone(&sched.shared), Arc::clone(&p1_node));
                    let th = thread::spawn(move || prepare_waiter_spare(&sh2, &n2));
                    assert!(zt.cap_prep_dock.wait_entered(Duration::from_secs(3)));
                    {
                        let mut g = lock_gate(&sched.shared.gate);
                        let old0 = std::mem::replace(&mut g.waiters[0], Arc::clone(&p1_node));
                        old0.wait_slot.store(SLOT_NONE, AtomicOrd::Relaxed);
                        p1_node.wait_slot.store(0, AtomicOrd::Relaxed);
                        assert_eq!(g.waiters.len(), g.waiters.capacity());
                    }
                    let inst_rel = zt.cap_installs.load(AtomicOrd::Relaxed);
                    let sk_rel = zt.cap_spare_skips.load(AtomicOrd::Relaxed);
                    zt.cap_prep_dock.release();
                    th.join()
                        .expect("S5 bare thread prepare_waiter_spare 正常返回"); // join 即 happens-after
                    assert!(
                        zt.cap_spare_skips.load(AtomicOrd::Relaxed) > sk_rel,
                        "S5: 重入时已有自身槽位必须走跳过安装分支"
                    );
                    assert_eq!(
                        zt.cap_installs.load(AtomicOrd::Relaxed),
                        inst_rel,
                        "S5: 重入时已占槽绝不得再安装新 backing"
                    );
                    assert!(sched.shared.check_gate_invariants());
                }

                // S6 (2466:36 `<`→`>` 阶段 B 重入 spare 支)：P1（裸测试线程直调 prepare_waiter_spare）candidate 停靠期间
                // 真实 worker W2 扩出 spare 槽 ⇒ P1 重入必须走 spare 跳过（不安装、backing 指针不变）。
                {
                    let (sched, _) = new_probe_tagged_scheduler();
                    let hold = cond_gate();
                    let hold_guard = OpenOnDrop(Arc::clone(&hold));
                    let w_owner = spawn_owner_busy_on(&sched, &hold);
                    let mut pool = vec![w_owner];
                    fill_to_full_capacity(&sched, &mut pool);
                    let zt = &sched.shared.z_test;
                    zt.cap_prep_once.store(true, AtomicOrd::SeqCst);
                    let p1_node = Arc::new(WorkerNode::new(90101));
                    let (sh2, n2) = (Arc::clone(&sched.shared), Arc::clone(&p1_node));
                    let th = thread::spawn(move || prepare_waiter_spare(&sh2, &n2));
                    assert!(zt.cap_prep_dock.wait_entered(Duration::from_secs(3)));
                    spawn_and_wait_published(&sched, &mut pool); // 真实 worker W2 扩容并占 1 槽，仍留 spare
                    let (l_now, c_now) = gate_len_cap(&sched.shared);
                    assert!(l_now < c_now);
                    let inst_after_w2 = zt.cap_installs.load(AtomicOrd::Relaxed);
                    let ptr_after_w2 = {
                        let g = lock_gate(&sched.shared.gate);
                        g.waiters.as_ptr() as usize
                    };
                    let sk_before_rel = zt.cap_spare_skips.load(AtomicOrd::Relaxed);
                    zt.cap_prep_dock.release();
                    th.join()
                        .expect("S6 bare thread prepare_waiter_spare 正常返回"); // join 即 happens-after
                    assert!(
                        zt.cap_spare_skips.load(AtomicOrd::Relaxed) > sk_before_rel,
                        "S6: P1 观察到他人 spare 必须计 spare_skips"
                    );
                    assert_eq!(
                        zt.cap_installs.load(AtomicOrd::Relaxed),
                        inst_after_w2,
                        "S6: 已有 spare 时 P1 不得再安装候选 backing"
                    );
                    let ptr_now = {
                        let g = lock_gate(&sched.shared.gate);
                        g.waiters.as_ptr() as usize
                    };
                    assert_eq!(ptr_now, ptr_after_w2, "S6: 已有 spare 时 backing 指针不变");
                    assert!(sched.shared.check_gate_invariants());
                    open_gate(&hold);
                    drop(hold_guard);
                    close_and_join_bounded(&mut pool, &sched);
                }
            }

            /// CD-1 / z-s9 §3.3-1：close 完成 Gate 段后被 State 锁挡住时，cancel 不取 State 锁，
            /// 仍能经 Gate 通知有界完成 CAS→CANCELLED；释放 State 后 close 正常清堆收尾。
            #[test]
            fn z_cancel_win_close_gate_done_before_state_drain() {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                let fired = Arc::new(AtomicBool::new(false));
                let ff = Arc::clone(&fired);
                let h = sched
                    .after(Duration::from_secs(60), move || {
                        ff.store(true, AtomicOrd::SeqCst);
                    })
                    .unwrap();

                let s_guard = lock(&sched.shared.state);
                let close_done = Arc::new(AtomicBool::new(false));
                let sched_c = Arc::clone(&sched);
                let cd = Arc::clone(&close_done);
                let t_close = thread::spawn(move || {
                    sched_c.close();
                    cd.store(true, AtomicOrd::SeqCst);
                });

                wait_until_z("close Gate 段完成并阻塞在 State 锁外", || {
                    let g = lock_gate(&sched.shared.gate);
                    g.closed_g && g.timer_owner.is_none() && g.backup.is_none()
                });
                assert!(
                    !s_guard.closed,
                    "主线程持 State 锁期间 close 不可能完成 State 段"
                );
                assert!(!close_done.load(AtomicOrd::SeqCst));

                assert!(
                    h.cancel(),
                    "Gate 已释放，cancel 无需 State 锁必须有界成功返回 true"
                );
                assert_eq!(h.cell.state.load(AtomicOrd::SeqCst), CANCELLED);
                assert!(
                    !close_done.load(AtomicOrd::SeqCst),
                    "State 锁释放前 close 不得提前完成"
                );

                drop(s_guard);
                t_close.join().expect("close 线程正常结束");
                assert!(close_done.load(AtomicOrd::SeqCst));
                assert!(sched.is_closed());
                assert_eq!(sched.live_registrations(), 0);
                assert!(!fired.load(AtomicOrd::SeqCst), "关闸并取消的任务不得点火");
                assert!(sched.shared.check_gate_invariants());
            }

            /// CD-1 / z-s9 §3.3-2：外部线程持 Gate 时，cancel 已完成 CAS 与 cancel_epoch 递增
            /// 但阻塞在 notify_four_sites 的 Gate 锁（证明 CAS 线性化点 ≠ 通知完成点）；
            /// 同持 Gate 窗内并发 WorkerHandle::drop（P4′ 也等 Gate）在放锁后全部完成。
            #[test]
            fn z_cancel_win_notify_gate_window_with_worker_stop() {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                let mut ws = vec![sched.spawn_worker(), sched.spawn_worker()];
                wait_until_z("两个 worker 已建立路由槽", || {
                    let g = lock_gate(&sched.shared.gate);
                    (g.timer_owner.is_some() as usize) + g.waiters.len() >= 2
                });

                let fired = Arc::new(AtomicBool::new(false));
                let ff = Arc::clone(&fired);
                let h = Arc::new(
                    sched
                        .after(Duration::from_secs(60), move || {
                            ff.store(true, AtomicOrd::SeqCst);
                        })
                        .unwrap(),
                );

                let g_guard = lock_gate(&sched.shared.gate);
                let gen0 = g_guard.generation;
                let epoch0 = sched.shared.cancel_epoch.load(AtomicOrd::SeqCst);
                let cancel_won = Arc::new(AtomicBool::new(false));
                let cancel_done = Arc::new(AtomicBool::new(false));
                let h_c = Arc::clone(&h);
                let (cw2, cd2) = (Arc::clone(&cancel_won), Arc::clone(&cancel_done));
                let t_cancel = thread::spawn(move || {
                    let w = h_c.cancel();
                    cw2.store(w, AtomicOrd::SeqCst);
                    cd2.store(true, AtomicOrd::SeqCst);
                });

                let w_last = ws.pop().unwrap();
                let t_stop = thread::spawn(move || drop(w_last));

                wait_until_z("cancel CAS 与 cancel_epoch 已落地", || {
                    h.cell.state.load(AtomicOrd::SeqCst) == CANCELLED
                        && sched.shared.cancel_epoch.load(AtomicOrd::SeqCst) == epoch0 + 1
                });
                assert!(
                    !cancel_done.load(AtomicOrd::SeqCst),
                    "持 Gate 期间 notify_four_sites 尚未完成"
                );
                assert_eq!(
                    g_guard.generation, gen0,
                    "持 Gate 期间 generation 尚未由 cancel 递增"
                );

                drop(g_guard);
                t_cancel.join().expect("cancel 线程正常结束");
                t_stop.join().expect("drop worker 句柄线程正常结束");
                assert!(cancel_won.load(AtomicOrd::SeqCst));
                assert!(cancel_done.load(AtomicOrd::SeqCst));
                assert!(lock_gate(&sched.shared.gate).generation > gen0);
                assert!(!fired.load(AtomicOrd::SeqCst), "已取消任务不得点火");
                assert!(sched.shared.check_gate_invariants());
                close_and_join_bounded(&mut ws, &sched);
            }

            /// CD-2 / z-s9 §3.3-3：非最早 deadline（60s，最早为 5s）任务的成功取消同样推进
            /// Gate generation 触发通知；停在 H2→H3 间的 backup 在 H3 因 generation 变化
            /// 弃用旧锚不提交，重入 H2 后下一次 H5 仍受 5s 最早锚约束而非 60s。
            #[test]
            fn z_cancel_non_earliest_h3_abandons_via_generation() {
                let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
                let hold_a = cond_gate();
                let hold_guard = OpenOnDrop(Arc::clone(&hold_a));
                let a_entered = Arc::new(AtomicBool::new(false));
                let (ae2, ha2) = (Arc::clone(&a_entered), Arc::clone(&hold_a));
                sched
                    .after(Duration::ZERO, move || {
                        ae2.store(true, AtomicOrd::SeqCst);
                        block_on_gate(&ha2);
                    })
                    .unwrap()
                    .detach();
                let mut ws = vec![sched.spawn_worker()];
                wait_until_z("A 忙", || a_entered.load(AtomicOrd::SeqCst));
                let _h_early = sched.after(Duration::from_secs(5), || {}).unwrap();
                let h_non_early = sched.after(Duration::from_secs(60), || {}).unwrap();
                ws.push(sched.spawn_worker());
                let b_node = Arc::clone(&ws[1].node);
                let zt = &sched.shared.z_test;
                wait_until_z("B 初 H5 睡稳", || {
                    b_node.park_state.load(AtomicOrd::Relaxed)
                });
                thread::sleep(ms(15));

                zt.h2_dock.arm();
                unpark_node(&b_node);
                assert!(
                    zt.h2_dock.wait_entered(Duration::from_secs(3)),
                    "B 停在 H2 后 H3 前"
                );
                let gen0 = lock_gate(&sched.shared.gate).generation;
                let arm_gen0 = zt.backup_arm_gen.load(AtomicOrd::Relaxed);

                assert!(h_non_early.cancel(), "非最早 60s 任务成功取消");
                assert_eq!(
                    lock_gate(&sched.shared.gate).generation,
                    gen0 + 1,
                    "CD-2：非最早成功取消也须经 notify_four_sites 推进 Gate generation"
                );

                zt.h3_dock.arm();
                zt.h2_dock.release();
                assert!(
                    zt.h3_dock.wait_entered(Duration::from_secs(3)),
                    "停在 H3 决策后"
                );
                assert_ne!(
                    zt.backup_phase.load(AtomicOrd::Relaxed),
                    ArmPhase::Committed as u8,
                    "generation 已变 ⇒ H3 不得提交旧锚"
                );
                assert_eq!(
                    zt.backup_arm_gen.load(AtomicOrd::Relaxed),
                    arm_gen0,
                    "未产生新提交"
                );

                zt.e5_dock.arm();
                zt.h3_dock.release();
                assert!(
                    zt.e5_dock.wait_entered(Duration::from_secs(3)),
                    "复核失败重入 H5"
                );
                let next_to_ms = zt.last_h5_timeout_ms.load(AtomicOrd::Relaxed);
                zt.e5_dock.release();
                assert!(
                    next_to_ms > 0 && next_to_ms < 10_000,
                    "下一次 H5 timeout 须受最早 5s 锚约束而非 60s（实测 {next_to_ms}ms）"
                );
                assert_eq!(zt.h5_without_h2_reentry.load(AtomicOrd::Relaxed), 0);

                open_gate(&hold_a);
                drop(hold_guard);
                close_and_join_bounded(&mut ws, &sched);
            }
        }
    }
}
