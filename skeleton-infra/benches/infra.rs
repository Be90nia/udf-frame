//! infra bench：执行/账本三组（fxscope_spawn_join / journal_append_line /
//! effect_steady_state）+ 池维度四组（蓝图 §11 第 9 项：借还热路径、饱和拒绝、
//! 字节预算争用）。
//!
//! 注意：CountingAllocator 由下方 `#[global_allocator]` 声明为**本二进制的**全局
//! 分配器（effect_steady_state 预算闸与全部 churn 读数的前提）——组计时同受每
//! 分配 2 次原子加的噪声；预算门为 10µs 量级，余量充足。**声明此前缺失**：计数
//! 恒 0 ⇒ 两组预算闸退化成 `0 - 0 == 0` 恒真（2026-11-23 补上，并由
//! `assert_allocator_instrumented` 在首个布局组 setup 把前提钉住）。
//!
//! State 布局指导证据（issue#53 / bd udf-frame-68t）三组：
//! `state_layout_update`（整体 vs 分片 × 总量 × 留存）、
//! `state_layout_update_scope`（选择性 vs 整体更新 + 分片粒度）、
//! `state_layout_retention`（陈旧长持 vs 滚动窗口 + 内存增长）。
//!
//! **只产数据**：池组不设阈值、不写机器相关基线注释（§9 性能实践——基线走
//! `perf.yml` 滚动 + artifacts）；本机实测数字落在 verify 报告里，不进源码。
//!
//! 多生产者准入/完成面（issue#96 / bd udf-frame-7is）两组：
//! `multi_producer_admission`（`try_dispatch` 纯准入）与
//! `multi_producer_dispatch`（`dispatch_with_receipt(..).wait()` 端到端）——
//! 矩阵（baseline / contention / bounded / slow reducer / causal feedback）与
//! 装置纪律见下方该节头注。
//!
//! 组合矩阵臂（issue#238 P0）一组 `effect_compose_matrix`：13 配置 ×
//! {reduce_only, dispatch} × 三路径 = 78 臂——口径见下方该节头注；三路径依赖
//! `compose` 域，由本 bench target 的 required-features 保证。
//!
//! 跑法（required-features 并集，见 Cargo.toml）：
//! `cargo bench -p udf-skeleton-infra --all-features --bench infra`

use std::cell::Cell;
use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use criterion::{BatchSize, Criterion, Throughput, black_box, criterion_group, criterion_main};
use serde::{Deserialize, Serialize};

use std_ext::cache::{SyncLruCache, SyncTtlCache};
use std_ext::scheduler::Scheduler;

use skeleton::notify::{Notify as _, NotifySink};
use skeleton::view::region_layout::{
    ENTRY_LEN, ENTRY_OFFSET_KIND, ENTRY_OFFSET_OFFSET, HEADER_LEN, OFFSET_PUBLISH_SEQ,
};
use skeleton::view::{BindingDecl, IntentMap, PayloadTag, ViewMap};
use skeleton::{Effect, EffectBuf, EffectWriter, Fragment, Infallible, Reducer, Store as _};
use skeleton_infra::compose_mut::{FragmentMut, transactional_reduce};
use skeleton_infra::fx::FxScope;
use skeleton_infra::memgov::{CountingAllocator, MemoryPool};
use skeleton_infra::objpool::{ByteBudget, ObjectPool};
use skeleton_infra::pool::{
    AbortPolicy, CallerRunsPolicy, DiscardOldestPolicy, DiscardPolicy, RejectPolicy, ThreadPool,
    ThreadPoolTuning,
};
use skeleton_infra::runtime::CloseWaitOutcome;
use skeleton_infra::runtime::{AdmissionOutcome, DispatchOutcome, SyncStore};
use skeleton_infra::view::RegionError;
use skeleton_infra::view::{
    Coverage, Derived, Encoders, IntentError, JsonEncoder, RegionBacking, RegionEncoder,
    RegionWriter, Sentinel, VecBacking, ViewBridge, read::RegionReader,
};
use skeleton_infra::{Journal, JournalError, JsonlJournal, ObjectPoolTuning, SizeClassPool};

// 组合矩阵共享夹具（本 bench target 的 required-features 含 compose，故无 feature 门控）。
#[path = "../src/test_support/compose_matrix_fixture.rs"]
mod compose_matrix_fixture;

// 分配面计量前提：CountingAllocator 必须是本二进制的全局分配器，否则
// live_*/total_* 恒 0（预算闸与 churn 表全部失真）。
#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator;

/// 计量前提闸：一次真实分配必须被记到。**不是**阈值——是「表在不在」的开关。
fn assert_allocator_instrumented() {
    let before = CountingAllocator::total_allocs();
    let probe = Arc::new(vec![0u8; 4096]);
    black_box(&probe);
    assert!(
        CountingAllocator::total_allocs() > before,
        "CountingAllocator 未装配为全局分配器：分配计量恒 0，预算闸 / churn 读数全部失真"
    );
}

// ---- effect_steady_state 的最小效果域（单效果 dispatch 稳态，零订阅者）----

#[derive(Clone, Debug)]
struct Hits(u64);

enum Act {
    Tick,
}

enum Beep {
    One,
}

struct Producer;

impl skeleton::Reducer for Producer {
    type State = Hits;
    type Action = Act;
    type Op = Beep;

    fn initial(&self) -> Hits {
        Hits(0)
    }

    fn reduce(&self, s: &Hits, _a: Act, out: &mut EffectWriter<Act, Beep>) -> Hits {
        out.push(Effect::Run {
            id: skeleton::EffectId::new(s.0 + 1),
            op: Beep::One,
        });
        Hits(s.0 + 1)
    }
}

struct Sink;

impl skeleton::EffectRuntime<Act, Beep> for Sink {
    fn run(&mut self, _effect: Effect<Act, Beep>, _back: &skeleton::ActionSender<Act>) {}
}

fn effect_steady_state(c: &mut Criterion) {
    let store = SyncStore::new(Producer, Sink);
    // 预热：队列/EffectBuf/通知缓冲到稳态容量（此后 dispatch 恒复用）。
    for _ in 0..1_000u64 {
        store.dispatch(Act::Tick);
    }
    // 预算闸：稳态每 dispatch 净新增分配=0——快照
    // `Arc::new(next)` 一配一释自抵消（快照即模型本体，口径扣除后=零新增）。
    // 口径注：live_allocs() 为净存活计数，净零无法区分「除快照外零分配」与
    // 「同量 churn」——churn 对账面已出厂（`CountingAllocator::total_allocs`/
    // `total_deallocs`，churn=total 差值）；本闸仍用 live 净额（预算=无净增量，
    // churn 辨识归采集器内存锚段双口径）。
    let before = CountingAllocator::live_allocs();
    store.dispatch(black_box(Act::Tick));
    assert_eq!(
        CountingAllocator::live_allocs() - before,
        0,
        "effect path steady state exceeded budget: nonzero net allocations per dispatch"
    );
    c.bench_function("effect_steady_state", |b| {
        b.iter(|| store.dispatch(black_box(Act::Tick)))
    });
}

// ---- effect_batch_forward：批量效果转发（每拍 k 条效果）----
//
// 每拍 reducer 产 k 条 Run 效果，转发环逐条摘除。旧形态 `Vec::remove(0)`
// 摘队首把尾部整体前移一格 ⇒ 排空 k 条共 k(k-1)/2 次元素搬移（O(k²)）；
// 环形缓冲摘队首零搬移（issue#43）。
//
// 本组**只产墙钟读数**：这条路径的墙钟被布局噪声主导，纳秒级读数不作证据；
// 元素搬移数与分配面的计数证据见 skeleton crate 单元测（元素搬移计数）与
// `tests/effect_fifo.rs`（分配事件面）。同码 dup 臂作噪声锚（byte-budget 臂
// 同款纪律：同 run 内两者一致 ⇒ 读数可信）。
struct BatchProducer {
    per_action: u64,
}

impl skeleton::Reducer for BatchProducer {
    type State = u64;
    type Action = u64;
    type Op = Beep;

    fn initial(&self) -> u64 {
        0
    }

    fn reduce(&self, s: &u64, _a: u64, out: &mut EffectWriter<u64, Beep>) -> u64 {
        for i in 0..self.per_action {
            out.push(Effect::Run {
                // id 每拍复用：历史 Run-ID 诊断默认关闭（issue#62）⇒ 本臂不登记
                // 任何 run id；启用后才是「有界最近集」（不再是只增集合）。
                id: skeleton::EffectId::new(i + 1),
                op: Beep::One,
            });
        }
        *s + 1
    }
}

fn effect_batch_forward(c: &mut Criterion) {
    let mut group = c.benchmark_group("effect_batch_forward");
    for k in [1u64, 4, 16, 64, 256, 1024, 4096] {
        let store = SyncStore::new(BatchProducer { per_action: k }, NullFx);
        // 预热：缓冲/队列到稳态容量（此后 dispatch 恒复用，无新增分配）。
        for _ in 0..10 {
            store.dispatch(1u64);
        }
        group.bench_function(format!("k{k}"), |b| {
            b.iter(|| store.dispatch(black_box(1u64)))
        });
        // 同码 dup 臂作噪声锚（byte-budget 臂同款纪律）。
        group.bench_function(format!("k{k}_dup"), |b| {
            b.iter(|| store.dispatch(black_box(1u64)))
        });
    }
    group.finish();
}

// ---- journal_append_line：BufWriter 缓冲态单行 append（无逐行 flush）----

#[derive(Debug, Serialize, Deserialize)]
struct BenchAction {
    id: u64,
    label: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct BenchState {
    seen: u64,
}

// 批 6A 关联类型化：A/S 由 Self 钉死，append 直呼零标注。
fn append_one(
    journal: &mut JsonlJournal<BenchAction, BenchState>,
    action: &BenchAction,
) -> Result<(), JournalError> {
    journal.append_action(action)
}

fn journal_append_line(c: &mut Criterion) {
    // 临时件归 crate 构建隔离目录，禁系统 TEMP/用户目录。
    let dir = Path::new("../../target-iso/bench-journal");
    std::fs::create_dir_all(dir).expect("mkdir target-iso/bench-journal");
    let path = dir.join("bench.jsonl");
    let _ = std::fs::remove_file(&path); // create_new 撞残留=Err，先清
    let mut journal =
        JsonlJournal::<BenchAction, BenchState>::create(&path).expect("create journal");
    let action = BenchAction {
        id: 1,
        label: "bench".to_string(),
    };

    c.bench_function("journal_append_line", |b| {
        b.iter(|| append_one(&mut journal, black_box(&action)).expect("append ok"))
    });

    journal.flush().expect("flush ok");
    drop(journal);
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_dir(dir);
}

fn fxscope_spawn_join(c: &mut Criterion) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("bench runtime");
    let scope = FxScope::new();
    c.bench_function("fxscope_spawn_join", |b| {
        // JoinSet::spawn 需运行时上下文（裸调 panic）——spawn+join 同闭包内 block_on，
        // 基线含每迭代一次 block_on 进出开销（current_thread 亚 µs 级）
        b.iter(|| {
            rt.block_on(async {
                let handle = scope.spawn_tracked(async { 1u8 }).expect("scope open");
                handle.join().await.expect("task ok")
            })
        })
    });
}

// ---- dispatch 每拍：命中 vs Cancel(unknown id) ----
//
// 对照 PerfProbe（`verify/perf-probe/` 的 `dispatch` 组，同机同树）：criterion
// 默认采样口径取数，与 probe 的 7 轮中位量级可比、绝对值随机器/负载漂移。
// 本机实测（i9-9900K@3.60GHz / Win 10.0.26200，criterion 默认采样中位）：
//   hit ≈ 82.0 ns/拍；cancel_unknown_id ≈ 114.8 ns/拍（差 ~33 ns = run_ids
//   查表 + miss 留痕）。两臂之差即效果转发路径的每拍成本。

/// 命中热路径：零效果、（下方 notify 组里另有零订阅/1 订阅两臂）。
struct Hit;

impl skeleton::Reducer for Hit {
    type State = u64;
    type Action = u64;
    type Op = Beep;

    fn initial(&self) -> u64 {
        0
    }

    fn reduce(&self, s: &u64, _a: u64, _out: &mut EffectWriter<u64, Beep>) -> u64 {
        s + 1
    }
}

/// Cancel 每拍：未知 id ⇒ 每次 dispatch 走 run_ids 查表 + miss 留痕路径。
struct CancelEachBeat;

impl skeleton::Reducer for CancelEachBeat {
    type State = u64;
    type Action = u64;
    type Op = Beep;

    fn initial(&self) -> u64 {
        0
    }

    fn reduce(&self, s: &u64, _a: u64, out: &mut EffectWriter<u64, Beep>) -> u64 {
        out.push(Effect::Cancel {
            id: skeleton::EffectId::new(999),
        });
        s + 1
    }
}

/// 空解释器（`Hit`/`CancelEachBeat` 的动作域）。
struct NullFx;

impl skeleton::EffectRuntime<u64, Beep> for NullFx {
    fn run(&mut self, _effect: Effect<u64, Beep>, _back: &skeleton::ActionSender<u64>) {}
}

/// GateAct 域的空解释器（满队列臂专用——NullFx 是 u64 域的）。
struct NullGateFx;

impl skeleton::EffectRuntime<GateAct, Beep> for NullGateFx {
    fn run(&mut self, _effect: Effect<GateAct, Beep>, _back: &skeleton::ActionSender<GateAct>) {}
}

/// 投递口：只落一个原子（O(1) 契约的最省形态，不引入测量噪声）。
struct Latest(Arc<AtomicU64>);

impl NotifySink for Latest {
    fn publish(&self, version: u64) {
        self.0.store(version, Ordering::Relaxed);
    }
}

fn dispatch_per_beat(c: &mut Criterion) {
    let mut group = c.benchmark_group("dispatch_per_beat");

    let hit = SyncStore::new(Hit, NullFx);
    for _ in 0..1_000u64 {
        hit.dispatch(0); // 预热：队列/缓冲到稳态容量
    }
    group.bench_function("hit", |b| b.iter(|| hit.dispatch(black_box(0))));
    hit.close();

    let cancel = SyncStore::new(CancelEachBeat, NullFx);
    for _ in 0..1_000u64 {
        cancel.dispatch(0);
    }
    // ⚠️ 2026-11-23（issue#62）语义变更：历史 Run-ID 诊断**默认关闭** ⇒ 本臂
    // 现在测的是「Cancel 投递的门闸-only 路径」（不再有 run_ids 查表 + miss
    // 留痕）。ID 保留以延续基线曲线，但**跨该日期的基线不可直接对比**；
    // 启用诊断的路径**未加臂**（未覆盖）。
    group.bench_function("cancel_unknown_id", |b| {
        b.iter(|| cancel.dispatch(black_box(0)))
    });
    cancel.close();

    group.finish();
}

// ---- notify 异步档：0 / 1 订阅者 ----
//
// 对照 PerfProbe（`verify/perf-probe/` 的 `notify` 组）：零异步订阅者 = 一次
// Acquire load 即返（与命中同量级）；1 订阅者 = 表锁收集 + 锁外 publish，
// 增量即投递成本。**分配面**：修复（2026-10-28）前每拍 `collect` 新建 Vec，
// total = 1.00 alloc/拍——下方预算闸钉住「有订阅者稳态零净分配」。
// 本机实测（同机同树，criterion 默认采样中位）：no_subscriber ≈ 86.0 ns/拍
// （= 命中 + 一次门控 load）；one_subscriber ≈ 114.5 ns/拍（增量 ~28 ns =
// 表锁收集 + publish）。
fn notify_dispatch(c: &mut Criterion) {
    let mut group = c.benchmark_group("notify_dispatch");

    let none = SyncStore::new(Hit, NullFx);
    for _ in 0..1_000u64 {
        none.dispatch(0);
    }
    group.bench_function("no_subscriber", |b| b.iter(|| none.dispatch(black_box(0))));
    none.close();

    let one = SyncStore::new(Hit, NullFx);
    let seen = Arc::new(AtomicU64::new(0));
    let _ticket = one.subscribe_notify(Latest(Arc::clone(&seen)));
    for _ in 0..1_000u64 {
        one.dispatch(0); // 预热：收集缓冲首撞容量（此后跨拍复用）
    }
    let before = CountingAllocator::live_allocs();
    one.dispatch(black_box(0));
    assert_eq!(
        CountingAllocator::live_allocs() - before,
        0,
        "1 订阅者稳态 dispatch 出现净分配：收集缓冲复用退化了"
    );
    group.bench_function("one_subscriber", |b| b.iter(|| one.dispatch(black_box(0))));
    drop(_ticket);
    one.close();

    group.finish();
}

// ---- 池维度（蓝图 §11 第 9 项）：借还热路径 / 饱和拒绝 / 字节预算争用 ----
//
// 统一口径：`Throughput::Elements(1)` 让输出同时给吞吐与单次成本；闭包内显式
// `drop(句柄)`，量的是「借出 + RAII 归还」一次完整往返。本节只产数据——阈值与
// 回归判据归 perf.yml 的滚动基线与 conformance 套件，不写进 bench。

// ---- 池维度①：ObjectPool 借还热路径（借用句柄，复用件）----

fn object_pool_acquire_drop(c: &mut Criterion) {
    let mut group = c.benchmark_group("object_pool_acquire_drop");
    group.throughput(Throughput::Elements(1));

    let pool = ObjectPool::new(16, 8, || Vec::<u8>::with_capacity(256));
    // 预热：留一件常驻 idle ⇒ 计时落在「pop 闲槽 + 归还留槽」的复用路径
    //（工厂新建/扫片/降级三路另有 tests/object_pool.rs 的语义闸，这里不混）。
    drop(pool.acquire());

    group.bench_function("reuse_round_trip", |b| {
        b.iter(|| {
            let buf = pool.acquire();
            black_box(&*buf);
            drop(buf);
        })
    });

    group.finish();
}

// ---- 池维度②：MemoryPool 借还（闲槽命中 vs 空池新建）----

fn memory_pool_acquire_drop(c: &mut Criterion) {
    let mut group = c.benchmark_group("memory_pool_acquire_drop");
    group.throughput(Throughput::Elements(1));
    let timeout = Duration::from_millis(50);

    // 闲槽命中：先还一件让其常驻 idle（此后每轮都命中同一槽）。
    let warm: MemoryPool<Vec<u8>> = MemoryPool::new(8, 4, Vec::new);
    drop(warm.acquire(timeout).expect("bench setup: warm idle slot"));
    group.bench_function("idle_hit_round_trip", |b| {
        b.iter(|| {
            let buf = warm.acquire(timeout).expect("idle slot available");
            black_box(&*buf);
            drop(buf);
        })
    });

    // 空池新建：setup 建池（不计时），计时 = 空池首借（工厂新建 + 配额记账）+
    // 归还——池每轮是新的，故恒走新建路径，无闲槽可命中。
    group.bench_function("empty_pool_create_round_trip", |b| {
        b.iter_batched(
            || MemoryPool::<Vec<u8>>::new(8, 4, Vec::new),
            |pool| {
                let buf = pool.acquire(Duration::ZERO).expect("fresh pool has quota");
                black_box(&*buf);
                drop(buf);
            },
            BatchSize::SmallInput,
        )
    });

    group.finish();
}

// ---- 池维度③：饱和 / 拒绝路径（只测「提交被拒」的处置成本）----

/// 饱和池装置：core = max = 1 + queue_cap = 1——一件闸任务占住唯一 worker
/// （sleep 等放行，不烧 CPU）、队列再塞一件 ⇒ 后续 `execute` 必走拒绝策略
/// （队列满且 `workers == max`，不会走 first-task 交接扩容）。
///
/// 返回放行闸：置 true 让闸任务退出，再由 [`drain_pool`] 收干净。
fn saturated_pool(policy: Arc<dyn RejectPolicy>) -> (ThreadPool, Arc<AtomicBool>) {
    let pool = ThreadPool::with_policy(ThreadPoolTuning::new(1, 1, 1), policy);
    let started = Arc::new(AtomicBool::new(false));
    let release = Arc::new(AtomicBool::new(false));

    let (started_task, release_task) = (Arc::clone(&started), Arc::clone(&release));
    pool.execute(move || {
        started_task.store(true, Ordering::Release);
        while !release_task.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(1));
        }
    })
    .expect("bench setup: gate task queued");

    while !started.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(1));
    }
    pool.execute(|| {})
        .expect("bench setup: filler task queued");

    (pool, release)
}

/// 拒绝路径守卫（**非性能阈值**）：饱和池上首轮提交必须让 `rejected` 前进一格。
/// 不设此闸则「池其实没饱和」时测的是入队路径，数字看着更快且完全失真。
fn expect_rejection(pool: &ThreadPool) {
    let before = pool.metrics().rejected;
    let _ = pool.execute(|| {});
    assert_eq!(
        pool.metrics().rejected,
        before + 1,
        "bench setup: saturated pool must reject (queue full + workers == max)"
    );
}

/// 收干净：放行闸任务 → shutdown → join（worker 不悬空）。
fn drain_pool(pool: &ThreadPool, release: &AtomicBool) {
    release.store(true, Ordering::Release);
    pool.shutdown();
    pool.join();
}

fn thread_pool_reject(c: &mut Criterion) {
    let mut group = c.benchmark_group("thread_pool_reject");
    group.throughput(Throughput::Elements(1));

    // Abort：拒绝 = 任务原样退还 + 拒收句柄析构（Box 擦除与锁内裁决都已计入）。
    let (abort_pool, abort_release) = saturated_pool(Arc::new(AbortPolicy));
    expect_rejection(&abort_pool);
    group.bench_function("abort", |b| {
        b.iter(|| {
            drop(
                abort_pool
                    .execute(|| {})
                    .expect_err("saturated pool rejects"),
            )
        })
    });
    drain_pool(&abort_pool, &abort_release);

    // CallerRuns：拒绝 = 提交线程内联执行（任务体是空闭包 ⇒ 只剩策略调用本身，
    // 用户任务体的成本不在本臂读数内）。
    let (caller_pool, caller_release) = saturated_pool(Arc::new(CallerRunsPolicy));
    expect_rejection(&caller_pool);
    group.bench_function("caller_runs", |b| {
        b.iter(|| {
            caller_pool
                .execute(|| {})
                .expect("caller-runs digests the task")
        })
    });
    drain_pool(&caller_pool, &caller_release);

    // Discard：静默丢弃——execute 返回 Ok 但任务不跑（新提交被弃、既有队列
    // 不动 ⇒ `discarded` 不变、`rejected` 照常 +1（issue#118 分账口径）；
    // issue#256 补臂）。
    let (discard_pool, discard_release) = saturated_pool(Arc::new(DiscardPolicy));
    expect_rejection(&discard_pool);
    group.bench_function("discard", |b| {
        b.iter(|| {
            let rejected_before = discard_pool.metrics().rejected;
            let discarded_before = discard_pool.metrics().discarded;
            discard_pool
                .execute(|| {})
                .expect("discard accepts then drops");
            let m = discard_pool.metrics();
            assert_eq!(
                m.rejected,
                rejected_before + 1,
                "策略触发必须计数（装置闸）"
            );
            assert_eq!(
                m.discarded, discarded_before,
                "静默弃新任务不吃既有队列（装置闸）"
            );
        })
    });
    drain_pool(&discard_pool, &discard_release);

    // DiscardOldest：换血——丢最旧排队任务、新任务入队（队列恒满形态；
    // 读数 = 锁内找最旧 + 丢弃 + 入队，issue#256 补臂）。
    let (oldest_pool, oldest_release) = saturated_pool(Arc::new(DiscardOldestPolicy));
    expect_rejection(&oldest_pool);
    group.bench_function("discard_oldest", |b| {
        b.iter(|| {
            let before = oldest_pool.metrics().discarded;
            oldest_pool
                .execute(|| {})
                .expect("discard-oldest swaps in the new task");
            assert_eq!(
                oldest_pool.metrics().discarded,
                before + 1,
                "换血丢弃必须计数（装置闸）"
            );
        })
    });
    drain_pool(&oldest_pool, &oldest_release);

    group.finish();
}

// ---- 池维度④：字节预算争用（共享 Arc<ByteBudget> 的账本锁成本）----
//
// 双臂 × 两线程度的 2×2 对照——「预算 vs 无预算」差价 = 归还 `try_take` / 借出
// `give_back` 的互斥量成本，「1 线程 vs 4 线程」差价 = 该锁的争用放大。预算
// 64KiB 容纳全部 idle 槽（16 × 256B），故本组不走超预算丢弃路径。
// 争用臂的吞吐列是「争用下的单线程成本」，不是聚合吞吐（陪跑线程不计入）。

fn byte_budget_contention(c: &mut Criterion) {
    let mut group = c.benchmark_group("byte_budget_contention");
    group.throughput(Throughput::Elements(1));

    let budget = Arc::new(ByteBudget::new(64 * 1024));
    let plain = ObjectPool::new(64, 16, || Vec::<u8>::with_capacity(256));
    let budgeted = ObjectPool::with_shared_byte_quota(
        64,
        16,
        || Vec::<u8>::with_capacity(256),
        Arc::clone(&budget),
        |buf: &Vec<u8>| buf.capacity(),
    );
    drop(plain.acquire());
    drop(budgeted.acquire());

    // 四臂同一往返形态，避免形态差异混进对照。
    let round_trip = |pool: &ObjectPool<Vec<u8>>| {
        let buf = pool.acquire();
        black_box(&*buf);
        drop(buf);
    };

    group.bench_function("unbudgeted_single_thread", |b| {
        b.iter(|| round_trip(&plain))
    });
    group.bench_function("budgeted_single_thread", |b| {
        b.iter(|| round_trip(&budgeted))
    });

    let stop_plain = AtomicBool::new(false);
    std::thread::scope(|s| {
        for _ in 0..3 {
            s.spawn(|| {
                while !stop_plain.load(Ordering::Relaxed) {
                    round_trip(&plain);
                }
            });
        }
        group.bench_function("unbudgeted_four_threads", |b| b.iter(|| round_trip(&plain)));
        // 同码 dup 臂作噪声锚：同 run 内两者一致 ⇒ 读数可信；跨 run 同一臂跳动 ⇒ 噪声在 run 之间（线程落点），
        // 不是稳定代码属性。判别「噪声 vs 效应」的实测依据（bd udf-frame-p6x）。
        group.bench_function("unbudgeted_four_threads_dup", |b| {
            b.iter(|| round_trip(&plain))
        });
        stop_plain.store(true, Ordering::Release);
    });

    let stop_budgeted = AtomicBool::new(false);
    std::thread::scope(|s| {
        for _ in 0..3 {
            s.spawn(|| {
                while !stop_budgeted.load(Ordering::Relaxed) {
                    round_trip(&budgeted);
                }
            });
        }
        group.bench_function("budgeted_four_threads", |b| {
            b.iter(|| round_trip(&budgeted))
        });
        // 同码 dup 臂作噪声锚（同上）。
        group.bench_function("budgeted_four_threads_dup", |b| {
            b.iter(|| round_trip(&budgeted))
        });
        stop_budgeted.store(true, Ordering::Release);
    });

    group.finish();
}

// ---- State 布局指导证据（issue#53 / bd udf-frame-68t）----
//
// 维护者定稿（issue#53 评论 2026-11-23）：本组只产**决策证据**——布局指导是给
// 消费方的通用建议（更新局部性 / 快照留存 / Fragment 组合），不是框架强制的
// 唯一表示形态。矩阵覆盖会改变决策的维度：整体 vs 分片、总量与分片粒度、
// 选择性 vs 整体更新、留存形态与内存增长。**含碎片化开销占优的反例**（小状态、
// 过度分片、整片更新三处整体态更快），禁读成「分片总是更快」。
//
// 装置口径（跨臂一致）：
// ① reducer 恒做一次状态构造（整体态 = 全量 `Vec` 拷贝；分片态 = 根
//    `Vec<Arc>` 浅拷贝 + 仅被改动分片的 `Arc::make_mut`）——值语义 reducer 的
//    固有税，与框架侧 `Arc::make_mut` 发布克隆分开读；
// ② 「发布前持有一份当前快照」= 一位读者在发布窗内持态 ⇒ 发布走 `make_mut`
//    克隆分支（README 大状态锚的最坏情形）；陈旧长持只在首拍触发；
// ③ 分配面读 `CountingAllocator` 累计面（churn）：**局限** = 分配器只见分配
//    事件、不见 memcpy 字节数（拷贝成本只体现在墙钟），realloc 计作换块
//    （alloc/dealloc 各 1）；`live_bytes` 是请求字节净额、非 RSS，同机同 run
//    内可比、跨平台不可比。**读数里还有一层分配器类别效应**：单次分配跨过
//    malloc 的 mmap 阈值后每次都要重新缺页+零页——本机实测每 MiB 拷贝 ≈ 210 µs
//    （~5 GB/s），而 64 KiB 拷贝 ≈ 2.3 µs（~28 GB/s）；故「整体态 vs 分片态」
//    的倍数里含这一段，不是纯 memcpy 带宽差;
// ④ 分片态与 `compose` 的 Fragment 对齐是**布局层面**的等价（分片边界 =
//    Fragment 切片边界）；本文件不 import `compose` 域，避免把 `compose` 塞进
//    bench 的 required-features（Cargo.toml 归 PM）。

const KIB: usize = 1024;
const MIB: usize = 1024 * 1024;
/// 分片态默认分片数（1 MiB / 16 = 64 KiB）。
const PARTITIONS: usize = 16;

/// 单拍触碰范围：改 1 字节（选择性）vs 改全部字节（整体更新，两布局同工作量）。
#[derive(Clone, Copy)]
enum UpdateScope {
    One,
    All,
}

/// 整体式状态：单块连续缓冲，`Clone` = 全量深拷贝。
#[derive(Clone, Debug)]
struct MonoState {
    bytes: Vec<u8>,
}

/// 分片状态：根 `Clone` 只拷 `Arc` 句柄；被改动且被快照钉住的分片才深拷贝。
#[derive(Clone, Debug)]
struct PartitionedState {
    partitions: Vec<Arc<Vec<u8>>>,
}

struct MonoReducer {
    total: usize,
    scope: UpdateScope,
}

impl skeleton::Reducer for MonoReducer {
    type State = MonoState;
    type Action = u8;
    type Op = skeleton::Infallible;

    fn initial(&self) -> MonoState {
        MonoState {
            bytes: vec![0u8; self.total],
        }
    }

    fn reduce(
        &self,
        s: &MonoState,
        a: u8,
        _out: &mut EffectWriter<u8, skeleton::Infallible>,
    ) -> MonoState {
        let mut next = s.clone(); // 整体态固有税：全量拷贝
        match self.scope {
            UpdateScope::One => next.bytes[0] = a,
            UpdateScope::All => next.bytes.fill(a),
        }
        next
    }
}

struct PartitionedReducer {
    partitions: usize,
    partition_bytes: usize,
    scope: UpdateScope,
}

impl skeleton::Reducer for PartitionedReducer {
    type State = PartitionedState;
    type Action = u8;
    type Op = skeleton::Infallible;

    fn initial(&self) -> PartitionedState {
        PartitionedState {
            partitions: (0..self.partitions)
                .map(|_| Arc::new(vec![0u8; self.partition_bytes]))
                .collect(),
        }
    }

    /// 两段税：根浅拷贝（逐片 `Arc` 计数 +1）恒发生；深拷贝落在被 `Arc::make_mut`
    /// 触碰的分片上——**但 `s.clone()` 已使每片计数 ≥2 ⇒ 被碰分片必深拷贝，与是否
    /// 持快照无关**（`examples/state_layout.rs` 实测：持/不持快照同为 65,536 B）。
    /// 快照只决定旧世代是否继续存活（留存成本），不决定这一拍拷不拷。
    fn reduce(
        &self,
        s: &PartitionedState,
        a: u8,
        _out: &mut EffectWriter<u8, skeleton::Infallible>,
    ) -> PartitionedState {
        let mut next = s.clone();
        match self.scope {
            UpdateScope::One => Arc::make_mut(&mut next.partitions[0])[0] = a,
            UpdateScope::All => {
                for p in &mut next.partitions {
                    Arc::make_mut(p).fill(a);
                }
            }
        }
        next
    }
}

fn mono_store(total: usize, scope: UpdateScope) -> SyncStore<MonoState, u8> {
    let store = SyncStore::new(MonoReducer { total, scope }, skeleton::NoFx);
    // 预热：队列/缓冲到稳态容量（此后每拍只剩状态拷贝）。
    for _ in 0..64 {
        store.dispatch(1);
    }
    store
}

fn partitioned_store(
    total: usize,
    partitions: usize,
    scope: UpdateScope,
) -> SyncStore<PartitionedState, u8> {
    let store = SyncStore::new(
        PartitionedReducer {
            partitions,
            partition_bytes: total / partitions,
            scope,
        },
        skeleton::NoFx,
    );
    for _ in 0..64 {
        store.dispatch(1);
    }
    store
}

/// 留存窗口：滚动持有最近 `len` 份快照（`len = 0` = 不持，发布原地写）。
/// 每拍先拉一份**当前**快照再发布 ⇒ 发布时当前世代恒被钉住（活跃读者形态）。
struct Window<S> {
    snaps: VecDeque<Arc<S>>,
    len: usize,
}

impl<S> Window<S> {
    fn new(len: usize) -> Self {
        Self {
            snaps: VecDeque::with_capacity(len),
            len,
        }
    }

    fn rotate(&mut self, current: Arc<S>) {
        if self.len == 0 {
            return;
        }
        self.snaps.push_back(current);
        if self.snaps.len() > self.len {
            self.snaps.pop_front();
        }
    }
}

/// 单拍：`window.len == 0` 时不拉快照（保护无留存臂的读数），否则在发布窗内
/// 持一份当前快照 ⇒ 发布走 `Arc::make_mut` 克隆分支。
fn beat<S, A, Op>(store: &SyncStore<S, A, Op>, window: &mut Window<S>, action: A)
where
    S: Clone + Send + Sync + 'static,
    A: Send + 'static,
    Op: Send + 'static,
{
    if window.len == 0 {
        store.dispatch(action);
        return;
    }
    window.rotate(store.snapshot());
    store.dispatch(action);
}

/// 每拍分配 / 释放事件数（churn 口径：live 净额对「即用即还」恒 0）。
fn churn(beats: u32, mut once: impl FnMut()) -> (f64, f64) {
    let allocs = CountingAllocator::total_allocs();
    let deallocs = CountingAllocator::total_deallocs();
    for _ in 0..beats {
        once();
    }
    let n = f64::from(beats);
    (
        (CountingAllocator::total_allocs() - allocs) as f64 / n,
        (CountingAllocator::total_deallocs() - deallocs) as f64 / n,
    )
}

struct ChurnRow {
    arm: String,
    allocs: f64,
    frees: f64,
}

/// 登记一条臂：先测 churn，再注册 Criterion 用例（同装置同窗口 ⇒ 可比）。
fn push_arm<S, A, Op>(
    group: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>,
    rows: &mut Vec<ChurnRow>,
    arm: String,
    store: &SyncStore<S, A, Op>,
    window: &mut Window<S>,
    action: A,
) where
    S: Clone + Send + Sync + 'static,
    A: Copy + Send + 'static,
    Op: Send + 'static,
{
    let (allocs, frees) = churn(16, || beat(store, window, action));
    rows.push(ChurnRow {
        arm: arm.clone(),
        allocs,
        frees,
    });
    group.bench_function(arm, |b| b.iter(|| beat(store, window, black_box(action))));
}

fn print_churn(title: &str, rows: &[ChurnRow]) {
    println!("\n== {title} ==");
    println!("{:<32} {:>12} {:>12}", "arm", "allocs/beat", "frees/beat");
    for r in rows {
        println!("{:<32} {:>12.2} {:>12.2}", r.arm, r.allocs, r.frees);
    }
}

/// 留存形态（④ 的自变量）。
#[derive(Clone, Copy)]
enum RetainShape {
    /// 不持快照（根发布原地写；分片深拷贝规则见 `PartitionedReducer::reduce`）
    None,
    /// 一份快照长持不刷新（陈旧世代；只有首拍触发发布克隆）
    Stale,
    /// 滚动窗口 `k`：每拍发布前拉一份当前快照，保留最近 `k` 份
    Window(usize),
}

impl RetainShape {
    fn label(self) -> &'static str {
        match self {
            RetainShape::None => "none",
            RetainShape::Stale => "stale1",
            RetainShape::Window(1) => "window1",
            RetainShape::Window(4) => "window4",
            RetainShape::Window(16) => "window16",
            RetainShape::Window(_) => "windowN",
        }
    }
}

/// 留存净字节：(live_bytes 增量, 每份留存快照钉住的净字节)。
/// 窗口按 2k 拍测（前 k 拍填窗、后 k 拍滚动稳态）；陈旧长持按 8 拍测。
/// **留存物必须活到读数之后**——放在 match 臂内的局部会在臂尾析构，量到的
/// 「增长」恒 0（本函数 2026-11-23 初版即栽在此，被 `state_layout_retention`
/// 的主张闸抓住）。
fn retention_bytes<S, A, Op>(
    store: &SyncStore<S, A, Op>,
    shape: RetainShape,
    action: A,
) -> (i64, i64)
where
    S: Clone + Send + Sync + 'static,
    A: Copy + Send + 'static,
    Op: Send + 'static,
{
    let (delta, retained) = match shape {
        RetainShape::None => {
            let before = CountingAllocator::live_bytes() as i64;
            for _ in 0..8 {
                store.dispatch(action);
            }
            (CountingAllocator::live_bytes() as i64 - before, 0)
        }
        RetainShape::Stale => {
            let stale = store.snapshot();
            let before = CountingAllocator::live_bytes() as i64;
            for _ in 0..8 {
                store.dispatch(action);
            }
            let delta = CountingAllocator::live_bytes() as i64 - before;
            black_box(&stale);
            (delta, 1)
        }
        RetainShape::Window(k) => {
            let mut window = Window::new(k);
            let before = CountingAllocator::live_bytes() as i64;
            for _ in 0..(2 * k as u32) {
                beat(store, &mut window, action);
            }
            let delta = CountingAllocator::live_bytes() as i64 - before;
            black_box(&window.snaps);
            (delta, k)
        }
    };
    (
        delta,
        if retained == 0 {
            0
        } else {
            delta / retained as i64
        },
    )
}

struct RetRow {
    layout: &'static str,
    shape: &'static str,
    delta: i64,
    per_snap: i64,
}

fn print_retention(rows: &[RetRow]) {
    println!("\n== retention growth (1 MiB total, 16 x 64 KiB shards) ==");
    println!(
        "{:<24} {:>16} {:>18}",
        "arm", "live delta B", "per snapshot B"
    );
    for r in rows {
        println!(
            "{:<24} {:>16} {:>18}",
            format!("{}/{}", r.layout, r.shape),
            r.delta,
            r.per_snap
        );
    }
}

fn per_snap_of(rows: &[RetRow], layout: &str, shape: &str) -> i64 {
    rows.iter()
        .find(|r| r.layout == layout && r.shape == shape)
        .expect("retention row present")
        .per_snap
}

/// ① 整体 vs 分片 × 总量 × 留存：交叉区（分片何时开始赢）与「无留存时整体态
/// 只剩 reducer 一次拷贝」的反例都在本组。16 臂含 16 MiB 臂，故测量窗收窄到
/// 2s/50 样本（臂间差距 ≫ 采样噪声）。
fn state_layout_update(c: &mut Criterion) {
    assert_allocator_instrumented();
    let mut group = c.benchmark_group("state_layout_update");
    group.throughput(Throughput::Elements(1));
    group.warm_up_time(Duration::from_secs(1));
    group.measurement_time(Duration::from_secs(2));
    group.sample_size(50);
    let mut rows = Vec::new();

    for (label, total) in [
        ("1k", KIB),
        ("64k", 64 * KIB),
        ("1m", MIB),
        ("16m", 16 * MIB),
    ] {
        for retain in [false, true] {
            let tag = if retain { "retain" } else { "noretain" };
            let window_len = if retain { 1 } else { 0 };

            let store = mono_store(total, UpdateScope::One);
            let mut window = Window::new(window_len);
            push_arm(
                &mut group,
                &mut rows,
                format!("mono_{label}_{tag}"),
                &store,
                &mut window,
                2,
            );

            let store = partitioned_store(total, PARTITIONS, UpdateScope::One);
            let mut window = Window::new(window_len);
            push_arm(
                &mut group,
                &mut rows,
                format!("sharded_{label}_{tag}"),
                &store,
                &mut window,
                2,
            );
        }
    }
    group.finish();
    print_churn("state_layout_update: per-beat allocation events", &rows);
}

/// ③⑤ 选择性 vs 整体更新 + 分片粒度（固定 1 MiB 总量；末两臂 1 KiB 总量）。
/// 反例臂：单片分装（同样字节、只多一层 `Arc` + 根 `Vec`）、触全部分片（同
/// 字节工作量、分片态多出 16 倍分配事件）、过度分片（1 KiB / 256 片：逐片
/// `Arc` 计数压过 4 字节拷贝）。
fn state_layout_update_scope(c: &mut Criterion) {
    assert_allocator_instrumented();
    let mut group = c.benchmark_group("state_layout_update_scope");
    group.throughput(Throughput::Elements(1));
    group.warm_up_time(Duration::from_secs(1));
    group.measurement_time(Duration::from_secs(2));
    group.sample_size(50);
    let mut rows = Vec::new();

    for retain in [false, true] {
        let tag = if retain { "retain" } else { "noretain" };
        let window_len = if retain { 1 } else { 0 };

        // 整体态：任何更新都要全量拷贝（无选择性可言）。
        let store = mono_store(MIB, UpdateScope::All);
        let mut window = Window::new(window_len);
        push_arm(
            &mut group,
            &mut rows,
            format!("mono_whole_{tag}"),
            &store,
            &mut window,
            2,
        );

        for (name, total, parts, scope) in [
            ("sharded_single", MIB, 1, UpdateScope::One),
            ("sharded_16parts_one", MIB, PARTITIONS, UpdateScope::One),
            ("sharded_16parts_all", MIB, PARTITIONS, UpdateScope::All),
            ("sharded_256parts_1k_one", KIB, 256, UpdateScope::One),
            ("sharded_256parts_1k_all", KIB, 256, UpdateScope::All),
        ] {
            let store = partitioned_store(total, parts, scope);
            let mut window = Window::new(window_len);
            push_arm(
                &mut group,
                &mut rows,
                format!("{name}_{tag}"),
                &store,
                &mut window,
                2,
            );
        }
    }
    group.finish();
    print_churn(
        "state_layout_update_scope: per-beat allocation events",
        &rows,
    );
}

/// ④ 留存形态 × 内存增长：陈旧长持（快照只在首拍触发发布克隆）vs 滚动窗口
/// （每拍发布都撞上当前世代）——「持有一份快照」这句话的两种读法在这里分叉。
fn state_layout_retention(c: &mut Criterion) {
    assert_allocator_instrumented();
    let mut group = c.benchmark_group("state_layout_retention");
    group.throughput(Throughput::Elements(1));
    group.warm_up_time(Duration::from_secs(1));
    group.measurement_time(Duration::from_secs(2));
    group.sample_size(50);

    // 墙钟臂：陈旧长持 vs 16 份滚动窗口（同状态同总量，只差留存形态）。
    {
        let store = mono_store(MIB, UpdateScope::One);
        let stale = store.snapshot();
        group.bench_function("mono_stale1", |b| {
            b.iter(|| {
                black_box(&stale);
                store.dispatch(black_box(2))
            })
        });
        let mut window = Window::new(16);
        group.bench_function("mono_window16", |b| {
            b.iter(|| beat(&store, &mut window, black_box(2)))
        });
    }
    {
        let store = partitioned_store(MIB, PARTITIONS, UpdateScope::One);
        let stale = store.snapshot();
        group.bench_function("sharded_stale1", |b| {
            b.iter(|| {
                black_box(&stale);
                store.dispatch(black_box(2))
            })
        });
        let mut window = Window::new(16);
        group.bench_function("sharded_window16", |b| {
            b.iter(|| beat(&store, &mut window, black_box(2)))
        });
    }

    // 内存面：每形态独立 store（上一形态的窗口快照不污染下一形态的基线）。
    let shapes = [
        RetainShape::None,
        RetainShape::Stale,
        RetainShape::Window(1),
        RetainShape::Window(4),
        RetainShape::Window(16),
    ];
    let mut rows = Vec::new();
    for shape in shapes {
        let store = mono_store(MIB, UpdateScope::One);
        let (delta, per_snap) = retention_bytes(&store, shape, 2);
        rows.push(RetRow {
            layout: "mono",
            shape: shape.label(),
            delta,
            per_snap,
        });
    }
    for shape in shapes {
        let store = partitioned_store(MIB, PARTITIONS, UpdateScope::One);
        let (delta, per_snap) = retention_bytes(&store, shape, 2);
        rows.push(RetRow {
            layout: "sharded",
            shape: shape.label(),
            delta,
            per_snap,
        });
    }
    group.finish();
    print_retention(&rows);

    // 布局主张闸：字节数由请求大小决定（非机器相关），同 run 内可比——分片态
    // + 选择性更新时留存一份快照应≈单分片字节，整体态≈全量。若哪天根克隆变深
    // 或更新绕过 `Arc::make_mut`，本闸即红。
    let mono_per_snap = per_snap_of(&rows, "mono", "window16");
    let sharded_per_snap = per_snap_of(&rows, "sharded", "window16");
    assert!(
        mono_per_snap >= (MIB / 2) as i64,
        "整体态留存一份快照应钉住约全量状态（实测 {mono_per_snap} 字节）"
    );
    assert!(
        sharded_per_snap <= (MIB / 8) as i64,
        "分片态 + 选择性更新留存一份快照应只钉住被改分片（实测 {sharded_per_snap} 字节）；\
         达到全量说明根克隆变深或更新绕过 Arc::make_mut"
    );
}

// ---- multi-producer 准入 / 完成面（issue#96 / bd udf-frame-7is）----
//
// 矩阵：baseline / contention(2·4·8·16·32) / bounded admission(small·saturated) /
// slow reducer / causal feedback。issue 的「try_dispatch 与 dispatch 不可混成一个
// 吞吐数」落在 **ID 面**（两个 group）：
//
// - `multi_producer_admission`：`try_dispatch` 纯准入（不等待完成边界）；
// - `multi_producer_dispatch`：`dispatch_with_receipt(..).wait()` 端到端完成边界
//   （与 `Store::dispatch` 同一完成承诺；用回执面是因为有界臂的 `Full` 在 legacy
//   `dispatch` 上是 panic——那是刻意选的 fail-visible 面，不是本组要测的东西）。
//
// 装置纪律（issue#96 实验实现约束 1–4）：
// ① 时序协调只用 `Barrier` + `mpsc`（启动 / 排空者入场 / 受控停顿），无 sleep；
// ② 生产者与排空者线程在**样本内创建一次**（`thread::scope`），计时窗只覆盖
//    「生产者开闸 → 全部返回」，线程创建不在窗内；
// ③ 每样本新建 Store（队列 / 账本池 / 订阅者从零起），warm-up 与测量由
//    criterion 分开；
// ④ 计时窗内**无 per-op 计时器** ⇒ 吞吐读数干净；p50/p95/p99 只在首个样本的
//    首轮采样（criterion 的 warm-up 轮），读数含每 op 两次 `Instant::now` 开销
//    （~20-30 ns/op，Windows）——量级判读用，绝对值不作 SLA。
//
// 指标口径：
// - 吞吐 = 元素/秒，元素 = **提交尝试数**（含 Full 拒绝）⇒ bounded 臂的吞吐是
//   「尝试率」，不是完成率；完成数另列；
// - 队列深 max/avg 由**生产者侧**抽样（每 1/8 提交量读一次 `pending_actions()`，
//   该读取两次队列锁，抽样成本 ~1/125 op）；正在 reduce 的 action 已出队 ⇒
//   不计入队列深（issue 明确要求）；
// - bounded saturated 臂：排空者持租约阻塞在 `MpAct::Pause` 的 channel 令牌上，
//   队列填满后剩余提交走 `Full`；`release_depth` = **放行前真实排队 population**
//   = 一次排空批的大小（唯一可直读 batch 的形态）+ `放行→排空` 墙钟；
// - slow reducer 臂 = reducer-heavy 控制组（定长确定性自旋，`black_box` 防折叠），
//   使「准入 / 排队 / 服务」三段可分离；
// - causal feedback 臂 = 每条外部 action 在 reducer 内 `Effect::Emit` 一条子动作，
//   与同 producer 数的 contention 臂之差即回灌成本。
//
// 两处非对称，都是装置可运行性要求，不是被测语义差异：
// ① **放行点**：admission 组生产者不阻塞 ⇒ 全批跑完再放行（提交期全程饱和，
//    便于量 Full 率与拒绝成本）；dispatch 组生产者阻塞在回执上 ⇒ 必须由主线程
//    观测到 `admission_full_count() > 0` 后放行（等全批跑完 = 死锁）。
// ② **公平性非保证**：并发生产者之间没有跨线程公平 FIFO（契约只承诺单生产者
//    程序序与入队线性化序）。本组按生产者统计完成数以**观测**饥饿，不做公平性
//    断言、也不暗示 mutex 提供严格公平。
//
// 不可直读项：contention 臂的「一次排空处理的批大小」无读侧计数（本票不改 src）；
// 只能由队列深抽样与尾延迟形态间接判读，见报告「未覆盖」段。

/// 生产者 / 排空者的动作域。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MpAct {
    /// 轻量外部动作。
    Nop,
    /// 因果回灌：reducer 内 Emit 一条子动作（同栈续转，不经解释器）。
    EmitChild,
    /// 受控停顿（只由排空者提交）：reducer 内等 channel 令牌，不用 sleep。
    Pause,
    /// reducer-heavy：定长确定性自旋（服务时间控制组）。
    Heavy,
}

/// 两个 API 面 = 两个 group（issue 约束 3）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MpMode {
    /// `try_dispatch`：只测准入，不等完成边界。
    Admission,
    /// `dispatch_with_receipt(..).wait()`：端到端完成边界。
    Dispatch,
}

#[derive(Clone, Copy, Debug)]
struct MpState {
    reduced: u64,
}

/// 受控停顿通道 + 服务时间控制。每次样本新建 store 时随之新建（无跨样本残留）。
struct MpReducer {
    /// 停顿放行通道（`MpAct::Pause` 的 reduce 里 recv 一条令牌）。
    gate: Mutex<mpsc::Receiver<()>>,
    /// 停顿入场信号：阻塞**之前**发一条 ⇒ 保证「排空者已持租约」先于生产者开闸，
    /// 否则生产者会自己夺租约、把停顿搬到自己的调用栈上。
    entered: Mutex<mpsc::Sender<()>>,
    /// `MpAct::Heavy` 的自旋轮数（0 = 不适用）。
    spin: u32,
}

impl skeleton::Reducer for MpReducer {
    type State = MpState;
    type Action = MpAct;
    type Op = std::convert::Infallible;

    fn initial(&self) -> MpState {
        MpState { reduced: 0 }
    }

    fn reduce(&self, s: &MpState, action: MpAct, out: &mut EffectWriter<MpAct>) -> MpState {
        match action {
            MpAct::Pause => {
                // 先报到场（主线程据此开闸），再阻塞等放行令牌。
                let _ = self.entered.lock().expect("entered 锁").send(());
                let _ = self.gate.lock().expect("gate 锁").recv();
            }
            MpAct::EmitChild => out.push(Effect::Emit(MpAct::Nop)),
            MpAct::Heavy => {
                let mut acc = s.reduced;
                for _ in 0..self.spin {
                    acc = acc
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                }
                black_box(acc);
            }
            MpAct::Nop => {}
        }
        MpState {
            reduced: s.reduced + 1,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct MpPlan {
    producers: usize,
    per_producer: u64,
    action: MpAct,
    mode: MpMode,
    /// 0 = unbounded（外部 ingress 不限）。
    capacity: usize,
    /// 排空者是否先进入受控停顿（bounded saturated 形态）。
    pause: bool,
    spin: u32,
}

#[derive(Clone, Copy, Debug, Default)]
struct MpProducerStats {
    submitted: u64,
    accepted: u64,
    full: u64,
    completed: u64,
    depth_max: usize,
    depth_sum: u64,
    depth_n: u64,
}

#[derive(Default)]
struct MpSample {
    producers: Vec<MpProducerStats>,
    /// 首个样本首轮采样（含 per-op 计时开销）。
    latencies: Vec<u64>,
    /// 放行前排队 population（= 一次排空批大小）。
    release_depth: usize,
    /// 放行 → 排空完成的墙钟。
    recovery_ns: u64,
    /// 样本结束时状态里的 reduce 计数（装置闸：应与「准入 + 排空者自提交」相符）。
    reduced: u64,
    /// 外部准入 Full 计数（store 读侧，fail-visible 面）。
    full_counter: u64,
}

fn mp_store(
    plan: &MpPlan,
) -> (
    SyncStore<MpState, MpAct>,
    mpsc::Sender<()>,
    mpsc::Receiver<()>,
) {
    let (release_tx, gate) = mpsc::channel();
    let (entered_tx, entered_rx) = mpsc::channel();
    let store = SyncStore::new(
        MpReducer {
            gate: Mutex::new(gate),
            entered: Mutex::new(entered_tx),
            spin: plan.spin,
        },
        skeleton::NoFx,
    );
    if plan.capacity > 0 {
        store.set_capacity(plan.capacity);
    }
    (store, release_tx, entered_rx)
}

/// 一个样本 = 一个新建 Store + 一轮（`iters` 次重复）。返回样本墙钟与统计。
///
/// 线程模型：N 个生产者 + 1 个排空者 + 本线程（计时与放行）。四个 Barrier 对应
/// 「开闸 → 排空者就位 → 生产者返回 → 本轮排空完成」四相位。
fn mp_sample(plan: &MpPlan, iters: u64, collect_lat: bool) -> (Duration, MpSample) {
    let (store, release_tx, entered_rx) = mp_store(plan);
    let store = Arc::new(store);
    let n = plan.producers;
    let start = Barrier::new(n + 2);
    let armed = Barrier::new(n + 1);
    let finished = Barrier::new(n + 1);
    let drained = Barrier::new(2);
    let mut residue = 0u64;
    // 装置闸的违规先记下来、**出计时窗后**再断言：在 scope 内 panic 会卡在
    // thread::scope 的 join 上（worker 还挂在 Barrier 上）⇒ 进程挂住、exe 被占。
    let mut saturated_missing = false;
    let mut residue_stuck = false;
    let drainer_own = AtomicU64::new(0);
    let (stats_tx, stats_rx) = mpsc::channel::<(MpProducerStats, Vec<u64>)>();
    let depth_every = (plan.per_producer / 8).max(1);
    let mut total = Duration::ZERO;
    let mut sample = MpSample::default();

    thread::scope(|scope| {
        // 引用（Copy）捕获：N 个生产者闭包共享同一组 Barrier / 原子，不各自持一份。
        let (start, armed, finished, drained) = (&start, &armed, &finished, &drained);
        let drainer_own = &drainer_own;
        for _ in 0..n {
            let store = Arc::clone(&store);
            let stats_tx = stats_tx.clone();
            scope.spawn(move || {
                let mut st = MpProducerStats::default();
                let mut lats: Vec<u64> = Vec::new();
                for round in 0..iters {
                    start.wait();
                    armed.wait();
                    let timed = collect_lat && round == 0;
                    for i in 0..plan.per_producer {
                        let t0 = Instant::now();
                        match plan.mode {
                            MpMode::Admission => match store.try_dispatch(plan.action) {
                                AdmissionOutcome::Accepted => st.accepted += 1,
                                AdmissionOutcome::Full => st.full += 1,
                                AdmissionOutcome::Closed => panic!("bench store 不闭门"),
                            },
                            MpMode::Dispatch => match store.dispatch_with_receipt(plan.action) {
                                Ok(receipt) => {
                                    st.accepted += 1;
                                    if receipt.wait() == DispatchOutcome::Completed {
                                        st.completed += 1;
                                    }
                                }
                                Err(AdmissionOutcome::Full) => st.full += 1,
                                Err(AdmissionOutcome::Closed) => panic!("bench store 不闭门"),
                                Err(AdmissionOutcome::Accepted) => {
                                    unreachable!("Accepted 不出现在 Err 位（回执面契约）")
                                }
                            },
                        }
                        if timed {
                            lats.push(t0.elapsed().as_nanos() as u64);
                        }
                        if i % depth_every == 0 {
                            let d = store.pending_actions();
                            st.depth_max = st.depth_max.max(d);
                            st.depth_sum += d as u64;
                            st.depth_n += 1;
                        }
                    }
                    st.submitted += plan.per_producer;
                    finished.wait();
                }
                let _ = stats_tx.send((st, lats));
            });
        }
        {
            let store = Arc::clone(&store);
            scope.spawn(move || {
                for _ in 0..iters {
                    start.wait();
                    if plan.pause {
                        // 夺租约 → 阻塞在受控停顿 → 放行后同一排空环把队列排空；
                        // 该调用返回即本轮的恢复点。
                        store.dispatch(MpAct::Pause);
                        drainer_own.fetch_add(1, Ordering::SeqCst);
                        drained.wait();
                    } else {
                        // 每轮只提**一条**自身动作：占住「无孤儿排空」的线性化点，
                        // 又不对扩展曲线造成固定份额的偏置。**不做**「排空到 idle」
                        // 的循环——那会与本轮生产者互相喂活（一方不断提交、另一方
                        // 的排空环永不空）⇒ 活锁 + 队列无界增长（2026-11-24 实测
                        // 撞到 20 GiB 分配失败）。单租约是结构不变量，不由本线程独享：
                        // 谁在无租约时准入，谁就排空（store 的既有语义）。
                        if let Ok(receipt) = store.dispatch_with_receipt(MpAct::Nop) {
                            let _ = receipt.wait();
                            drainer_own.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                }
            });
        }
        for _ in 0..iters {
            start.wait();
            if plan.pause {
                entered_rx.recv().expect("排空者必须进入受控停顿");
            }
            armed.wait();
            let t0 = Instant::now();
            if plan.pause && plan.mode == MpMode::Dispatch {
                // 完成边界面：生产者阻塞在各自回执上 ⇒ 必须观测到「队列已满」后
                // 放行；等全批返回 = 死锁。
                let mut guard = 0u64;
                while guard < 50_000_000 && store.admission_full_count() == 0 {
                    guard += 1;
                    std::hint::spin_loop();
                }
                if store.admission_full_count() == 0 {
                    // 观测不到 Full = 形态没成立；**照样放行**让本轮收敛，出窗后报红。
                    saturated_missing = true;
                }
                sample.release_depth = sample.release_depth.max(store.pending_actions());
                let _ = release_tx.send(());
            }
            finished.wait();
            total += t0.elapsed();
            if plan.pause {
                if plan.mode == MpMode::Admission {
                    // 准入面生产者不阻塞 ⇒ 全批跑完再放行（提交期全程饱和）。
                    sample.release_depth = sample.release_depth.max(store.pending_actions());
                    let _ = release_tx.send(());
                }
                let t1 = Instant::now();
                drained.wait();
                sample.recovery_ns = sample.recovery_ns.max(t1.elapsed().as_nanos() as u64);
            } else {
                // 本轮残留在**计时窗外**收干净：否则它会被算进下一轮，破坏
                // 「每样本独立」口径（守卫防装置失真导致的静默挂死）。
                let mut guard = 0u32;
                while guard < 10_000 && store.pending_actions() > 0 {
                    guard += 1;
                    if let Ok(receipt) = store.dispatch_with_receipt(MpAct::Nop) {
                        let _ = receipt.wait();
                        residue += 1;
                    }
                }
                if store.pending_actions() > 0 {
                    residue_stuck = true;
                }
            }
        }
    });
    drop(stats_tx);
    for (st, lats) in stats_rx.iter() {
        sample.producers.push(st);
        sample.latencies.extend(lats);
    }
    sample.reduced = store.snapshot().reduced;
    sample.full_counter = store.admission_full_count();
    assert!(
        !saturated_missing,
        "bounded saturated 臂未观测到 Full（装置失真：饱和形态不成立）"
    );
    assert!(!residue_stuck, "残留排空未收敛（装置失真）");
    mp_check(plan, &sample, drainer_own.load(Ordering::SeqCst) + residue);
    (total, sample)
}

/// 装置闸（**非性能阈值**）：读数若成立不了这些结构性事实，就说明装置失真、
/// 数字无意义，宁可红。
fn mp_check(plan: &MpPlan, sample: &MpSample, own_reduces: u64) {
    assert_eq!(
        sample.producers.len(),
        plan.producers,
        "生产者统计缺失：有生产者线程未交付读数"
    );
    let accepted: u64 = sample.producers.iter().map(|p| p.accepted).sum();
    let expected = accepted
        * if plan.action == MpAct::EmitChild {
            2
        } else {
            1
        }
        + own_reduces;
    assert_eq!(
        sample.reduced, expected,
        "reduce 计数与准入统计不符（accepted={accepted} + 排空侧自提交/残留={own_reduces}，\
         feedback 臂应翻倍）：有 action 丢失或被重复处理"
    );
    if plan.pause {
        assert_eq!(
            sample.release_depth, plan.capacity,
            "bounded saturated 臂放行前队列应恰好填满容量（实测 {} / 容量 {}）",
            sample.release_depth, plan.capacity
        );
        assert!(
            sample.full_counter > 0,
            "bounded saturated 臂未产生任何 Full：饱和形态未成立"
        );
    }
}

fn mp_print(id: &str, plan: &MpPlan, sample: &MpSample, iters: u64) {
    let per: Vec<String> = sample
        .producers
        .iter()
        .map(|p| format!("{}/{}/{}/{}", p.submitted, p.accepted, p.full, p.completed))
        .collect();
    let depth_max = sample
        .producers
        .iter()
        .map(|p| p.depth_max)
        .max()
        .unwrap_or(0);
    let depth_sum: u64 = sample.producers.iter().map(|p| p.depth_sum).sum();
    let depth_n: u64 = sample.producers.iter().map(|p| p.depth_n).sum();
    let avg = if depth_n == 0 {
        0.0
    } else {
        depth_sum as f64 / depth_n as f64
    };
    let mut lat = sample.latencies.clone();
    lat.sort_unstable();
    let pct = |q: usize| {
        if lat.is_empty() {
            0
        } else {
            lat[(lat.len() - 1) * q / 100]
        }
    };
    eprintln!(
        "[multi-producer] {id} —— 生产者={} 每生产者提交/轮={} action={:?} 模式={:?} 容量={} 轮数={iters}",
        plan.producers, plan.per_producer, plan.action, plan.mode, plan.capacity
    );
    eprintln!("  每生产者 提交/准入/Full/完成 = {}", per.join(" | "));
    eprintln!(
        "  full_counter={} reduced={} 队列深 max/avg={}/{}（生产者侧抽样 {} 次）",
        sample.full_counter, sample.reduced, depth_max, avg, depth_n
    );
    if plan.pause {
        eprintln!(
            "  release_depth(一次排空批)={} 放行→排空={:.1} µs",
            sample.release_depth,
            sample.recovery_ns as f64 / 1000.0
        );
    }
    eprintln!(
        "  p50/p95/p99 = {} / {} / {} ns（首轮样本，含 per-op 计时开销）",
        pct(50),
        pct(95),
        pct(99)
    );
    // 饥饿观测：已准入但一次都没完成的生产者（公平性非 API 保证，只如实报告）。
    // 准入面不等待完成边界 ⇒ 该面的 completed 恒 0，只在完成边界面对照。
    let starved: Vec<usize> = if plan.mode == MpMode::Dispatch {
        sample
            .producers
            .iter()
            .enumerate()
            .filter(|(_, p)| p.accepted > 0 && p.completed == 0)
            .map(|(i, _)| i)
            .collect()
    } else {
        Vec::new()
    };
    if !starved.is_empty() {
        eprintln!("  WARN 生产者 {starved:?} 有准入但零完成（观测到饥饿，非 API 保证）");
    }
}

fn mp_id(plan: &MpPlan) -> String {
    let n = plan.producers;
    match plan.action {
        MpAct::Heavy => format!("slow_reducer_p{n}"),
        MpAct::EmitChild => format!("causal_feedback_p{n}"),
        MpAct::Nop if plan.pause => format!("bounded_saturated_p{n}"),
        MpAct::Nop if plan.capacity > 0 => format!("bounded_small_p{n}"),
        MpAct::Nop if n == 1 => "baseline_p1".to_string(),
        MpAct::Nop => format!("contention_p{n}"),
        MpAct::Pause => unreachable!("Pause 只由排空者提交"),
    }
}

fn mp_plans(mode: MpMode) -> Vec<MpPlan> {
    let mut plans = Vec::new();
    let mut push = |producers, per_producer, action, capacity, pause, spin| {
        plans.push(MpPlan {
            producers,
            per_producer,
            action,
            mode,
            capacity,
            pause,
            spin,
        })
    };
    push(1, 2000, MpAct::Nop, 0, false, 0);
    for n in [2, 4, 8, 16, 32] {
        push(n, 1000, MpAct::Nop, 0, false, 0);
    }
    for n in [2, 4, 8, 16, 32] {
        push(n, 1000, MpAct::Nop, 64, false, 0);
    }
    for n in [4, 8, 16, 32] {
        // 饱和形态：容量 2 **必须**小于生产者数——完成边界面每个生产者同时只
        // 有 1 条在途（阻塞在自己的回执上），队列占用的上界 = min(n, cap)；
        // n ≤ cap 时永远填不满 ⇒ 观测不到 Full（实测 n=2/cap=8 即此形态）。
        push(n, 5000, MpAct::Nop, 2, true, 0);
    }
    for n in [1, 2, 4, 8, 16] {
        push(n, 100, MpAct::Heavy, 0, false, 1000);
    }
    push(4, 1000, MpAct::EmitChild, 0, false, 0);
    plans
}

fn mp_group(c: &mut Criterion, mode: MpMode) {
    let name = match mode {
        MpMode::Admission => "multi_producer_admission",
        MpMode::Dispatch => "multi_producer_dispatch",
    };
    let mut group = c.benchmark_group(name);
    // 臂多（22）× 每臂都要起线程，故把单臂测量窗与样本数收窄（臂间差距远大于
    // 采样噪声；完整矩阵的绝对值判读留给 perf.yml 的滚动基线）。
    group.sample_size(10);
    group.warm_up_time(Duration::from_millis(300));
    group.measurement_time(Duration::from_secs(1));
    for plan in mp_plans(mode) {
        let id = mp_id(&plan);
        group.throughput(Throughput::Elements(
            plan.producers as u64 * plan.per_producer,
        ));
        group.bench_function(&id, |b| {
            // 每臂独立的统计闸：延迟采样只在**本臂**的首个样本（warm-up 轮）做，
            // 统计块每臂打一次——共用变量会让第二个臂起全部静默。
            let mut lat_done = false;
            let mut printed = false;
            b.iter_custom(|iters| {
                let collect_lat = !lat_done;
                let (spent, sample) = mp_sample(&plan, iters, collect_lat);
                lat_done |= collect_lat;
                if !printed {
                    printed = true;
                    mp_print(&id, &plan, &sample, iters);
                }
                spent
            });
        });
    }
    group.finish();
}

fn multi_producer_admission(c: &mut Criterion) {
    mp_group(c, MpMode::Admission);
}

fn multi_producer_dispatch(c: &mut Criterion) {
    mp_group(c, MpMode::Dispatch);
}

/// 一次 `fetch_add(1, Relaxed)` 的成本——`CountingAllocator` 干扰的**上界**估计量。
///
/// 用途：把 `state_layout_*` 臂每拍的分配事件数换算成「时间上界」，判断实测差
/// 距能否由 instrumentation 的原子开销解释。**上界而非精确值**，因为：
/// ① 分配器包装本身的间接成本（栈帧 / 分支 / TLS 查找）两侧共有，本臂不含，
///    这部分会被算进「上界」之外 ⇒ 只覆盖原子面；
/// ② 生产里的计数原子与业务数据同处 hot 进程，cache line 竞争下单点成本通常
///    高于本臂的独占计数器；
/// ③ 不同计数点可能是 `fetch_add` 之外的形态（`load` 更便宜），故按最贵形态取。
static MICRO_RMW_COUNTER: AtomicUsize = AtomicUsize::new(0);

fn alloc_atomics(c: &mut Criterion) {
    let mut group = c.benchmark_group("alloc_atomics");
    group.throughput(Throughput::Elements(1));
    group.bench_function("relaxed_rmw", |b| {
        b.iter(|| {
            let prev = MICRO_RMW_COUNTER.fetch_add(1, Ordering::Relaxed);
            black_box(prev)
        })
    });
    group.finish();
}

// ---- ViewBridge 发布 / 通知热路径（#169 / #174）----
//
// 口径：单线程、预热后稳态；吞吐只作参考（环境相关，跨会话单点不可比）。判别力
// 证据在 tests/view_bridge_test.rs 的确定性分配锚（每拍 N 次 / 每绑定 1 次）。
// arena 满时的换区全量重编是稳态的一部分（长跑会周期性出现）。

#[derive(Clone, Default)]
struct ViewApp {
    count: u32,
}

struct ViewReducer;

impl Reducer for ViewReducer {
    type State = ViewApp;
    type Action = u32;
    type Op = Infallible;
    fn initial(&self) -> ViewApp {
        ViewApp::default()
    }
    fn reduce(&self, s: &ViewApp, a: u32, _: &mut EffectWriter<u32, Infallible>) -> ViewApp {
        ViewApp { count: s.count + a }
    }
}

/// N 绑定宽面： = 哨兵过滤 workload（每拍只有 1 个绑定变更）。
struct ViewMapN {
    decls: &'static [BindingDecl],
    filtered: bool,
}

impl ViewMap<ViewApp> for ViewMapN {
    type View = u32;
    fn bindings(&self) -> &[BindingDecl] {
        self.decls
    }
    fn project(&self, index: usize, s: &ViewApp) -> u32 {
        s.count.wrapping_mul(1_000).wrapping_add(index as u32)
    }
    fn input_changed(&self, index: usize, s: &ViewApp) -> bool {
        !self.filtered || (s.count as usize) % self.decls.len() == index
    }
}

struct VJson;

impl JsonEncoder for VJson {
    type View = u32;
    fn covers(&self) -> Coverage {
        Coverage::All
    }
    fn to_json(&self, v: &u32) -> serde_json::Value {
        serde_json::json!(v)
    }
}

struct VRegion;

impl RegionEncoder for VRegion {
    type View = u32;
    fn covers(&self) -> Coverage {
        Coverage::All
    }
    fn encode(&self, v: &u32, w: &mut RegionWriter) {
        w.u64(u64::from(*v));
    }
}

type ViewBench = ViewBridge<ViewApp, u32, ViewMapN, ViewIntent, VJson, VRegion>;

struct ViewIntent;

impl IntentMap<u32> for ViewIntent {
    type Wire = serde_json::Value;
    type Err = IntentError;
    fn intent(&self, w: serde_json::Value) -> Result<u32, IntentError> {
        w.as_u64()
            .map(|n| n as u32)
            .ok_or_else(|| IntentError::malformed("expect number"))
    }
}

fn view_decls(n: usize) -> &'static [BindingDecl] {
    let decls: Vec<BindingDecl> = (0..n)
        .map(|i| BindingDecl {
            path: Box::leak(format!("/b{i}").into_boxed_str()),
            kind: PayloadTag(1),
        })
        .collect();
    Box::leak(decls.into_boxed_slice())
}

fn view_bridge(
    decls: &'static [BindingDecl],
    filtered: bool,
    region_capacity: Option<usize>,
) -> ViewBench {
    let bridge = ViewBridge::mount(
        SyncStore::new(ViewReducer, skeleton::NoFx),
        ViewMapN { decls, filtered },
        ViewIntent,
        Encoders {
            json: Some(VJson),
            region: region_capacity.map(|capacity| {
                (
                    VRegion,
                    Arc::new(VecBacking::new(capacity)) as Arc<dyn RegionBacking>,
                )
            }),
        },
    )
    .expect("static declarations are well-formed");
    for decl in decls {
        bridge.bind(decl.path).expect("declared + covered");
    }
    bridge.seal().expect("seal before dispatch");
    bridge
}
/// 并发臂装配变体：背衬由调用方持有（读者侧需要同一 `Arc<dyn RegionBacking>`，
/// `view_bridge` 自建背衬不外借）。装配序与 `view_bridge` 同形（mount→bind→seal）。
fn view_bridge_with_backing(
    decls: &'static [BindingDecl],
    backing: Arc<dyn RegionBacking>,
) -> ViewBench {
    let bridge = ViewBridge::mount(
        SyncStore::new(ViewReducer, skeleton::NoFx),
        ViewMapN {
            decls,
            filtered: false,
        },
        ViewIntent,
        Encoders {
            json: Some(VJson),
            region: Some((VRegion, backing)),
        },
    )
    .expect("static declarations are well-formed");
    for decl in decls {
        bridge.bind(decl.path).expect("declared + covered");
    }
    bridge.seal().expect("seal before dispatch");
    bridge
}

/// #169：N 个变更绑定的一拍（JSON + Region 部署，含发布事务）。
fn view_publish(c: &mut Criterion) {
    let mut group = c.benchmark_group("view_publish");
    for bindings in [1usize, 16, 256] {
        let bridge = view_bridge(view_decls(bindings), false, Some(1 << 20));
        for _ in 0..64u32 {
            bridge.send_intent(serde_json::json!(1)).unwrap(); // 预热：scratch 容量
        }
        group.throughput(Throughput::Elements(bindings as u64));
        group.bench_function(format!("changed_{bindings}"), |b| {
            b.iter(|| bridge.send_intent(black_box(serde_json::json!(1))).unwrap())
        });
    }
    group.finish();
}

/// #174：一拍通知（仅 JSON 部署 ⇒ 只量投影 + 两阶段提交面），两种 workload。
fn view_notify(c: &mut Criterion) {
    let mut group = c.benchmark_group("view_notify");
    for filtered in [false, true] {
        for bindings in [1usize, 16, 64, 256] {
            let bridge = view_bridge(view_decls(bindings), filtered, None);
            for _ in 0..64u32 {
                bridge.send_intent(serde_json::json!(1)).unwrap();
            }
            let tag = if filtered { "filtered" } else { "all" };
            group.throughput(Throughput::Elements(bindings as u64));
            group.bench_function(format!("{tag}_{bindings}"), |b| {
                b.iter(|| bridge.send_intent(black_box(serde_json::json!(1))).unwrap())
            });
        }
    }
    group.finish();
}

// ---- ViewBridge 区域读侧扫描（issue#247）----
//
// 口径：同一次 `read_snapshot` 扫描（Header/Index 走查 + 重复 BindingId 检测 +
// 逐段解码），字节在 iter 外用共享夹具构造（`view_region_fixture`），吞吐按
// 条目数。三分布 × 三规模 9 臂（dense/sparse/hostile × 1k/10k/50k）+ 大字节
// 载荷 2 臂。判读纪律：修复前后用 OLD↔NEW 同会话交替配对（≥8 轮、奇偶轮换、
// 直接调 exe），本组不设阈值、不写机器相关基线（§9 性能实践）。
#[path = "../src/test_support/view_region_fixture.rs"]
mod view_region_fixture;

fn view_region_scan(c: &mut Criterion) {
    use view_region_fixture::{DECLS_KIND1, Dist, region_scan_fixture};
    let mut group = c.benchmark_group("view_region_scan");
    // 分钟级采样纪律（机械盘）：单组 ≈ 9 臂 × ~1.5s。
    group.warm_up_time(Duration::from_millis(400));
    group.measurement_time(Duration::from_secs(1));
    group.sample_size(30);
    for (dist_name, dist) in [
        ("dense", Dist::Dense),
        ("sparse", Dist::Sparse),
        ("hostile", Dist::Hostile),
    ] {
        for n in [1_000usize, 10_000, 50_000] {
            let bytes = region_scan_fixture(n, dist);
            let decls = &DECLS_KIND1[..];
            group.throughput(Throughput::Elements(n as u64));
            group.bench_function(format!("{dist_name}_{n}"), |b| {
                b.iter(|| {
                    RegionReader::read_snapshot(black_box(&bytes), decls).expect("valid region")
                })
            });
        }
    }
    group.finish();
}

/// D-247-2 基线臂：`TAG_BYTES` 逐字节 `Value::Array` 物化的扫描代价（计时面；
/// 分配/峰值数字由 `tests/view_region_scan.rs` 用 CountingAllocator 计量）。
fn view_bytes_payload(c: &mut Criterion) {
    use view_region_fixture::{DECLS_KIND1, region_bytes_fixture};
    let mut group = c.benchmark_group("view_bytes_payload");
    group.warm_up_time(Duration::from_millis(400));
    group.measurement_time(Duration::from_secs(1));
    group.sample_size(30);
    for size in [64 * 1024usize, 1024 * 1024] {
        let bytes = region_bytes_fixture(size);
        let decls = &DECLS_KIND1[..];
        group.throughput(Throughput::Bytes(size as u64));
        group.bench_function(format!("value_{size}"), |b| {
            b.iter(|| RegionReader::read_snapshot(black_box(&bytes), decls).expect("valid region"))
        });
    }
    group.finish();
}
/// G38-D3 配对门禁臂：机制胞发布热路径（`CellState::publish`，#157 两阶段代际
/// 协议）。桥级 view_notify/view_publish 不经胞发布（bench ViewMapN 无哨兵胞），
/// 胞面单列。交替键 ⇒ 每迭代恰一次采纳发布（代际 +1，含一次 `Arc` 句柄分配——
/// 胞热路径的真实成本面）。OLD↔NEW 配对判读：verify/2026-12-17-wave3/gh-314/。
fn view_cells(c: &mut Criterion) {
    let mut group = c.benchmark_group("view_cells");
    group.warm_up_time(Duration::from_millis(400));
    group.measurement_time(Duration::from_secs(1));
    group.sample_size(30);
    // 单胞：键逐迭代递增 ⇒ 每迭代必未命中 → 抽取 + 比对 + 发布。
    let sentinel: Sentinel<u64, u64> = Sentinel::new(|s| *s);
    let mut i: u64 = 0;
    group.bench_function("sentinel_publish_1", |b| {
        b.iter(|| {
            black_box(sentinel.changed(black_box(&i)));
            i += 1;
        })
    });
    // 16 胞轮转：每胞各持一代际，同键逐胞发布（宽绑定表的逐胞发布面）。
    let cells: Vec<Sentinel<u64, u64>> = (0..16).map(|_| Sentinel::new(|s| *s)).collect();
    group.bench_function("sentinel_publish_16", |b| {
        b.iter(|| {
            for cell in &cells {
                black_box(cell.changed(black_box(&i)));
            }
            i += 1;
        })
    });
    // Derived 未命中：抽取 + compute + 发布 + 值 Clone（u64 形态）。
    let derived: Derived<u64, u64, u64> = Derived::new(|s: &u64| *s, |k| k.wrapping_mul(3));
    group.bench_function("derived_miss_1", |b| {
        b.iter(|| {
            black_box(derived.get(black_box(&i)));
            i += 1;
        })
    });
    group.finish();
}

/// G39 reader 资源/并发证据臂（issue#315）：声明词表规模（O(N×D) 目标场景）、
/// 65536 绑定扩展、读器×写者并发、retry 压力。declsd/dense_65536 臂参与
/// OLD↔NEW 对照证据（verify/2026-12-17-wave3/gh-315/）；并发臂仅 NEW 证据。
fn view_region_reader_resource(c: &mut Criterion) {
    use view_region_fixture::{DECLS_KIND1, Dist, region_scan_fixture, region_scan_fixture_kinds};
    let mut group = c.benchmark_group("view_region_reader_resource");
    group.warm_up_time(Duration::from_millis(400));
    group.measurement_time(Duration::from_secs(1));
    group.sample_size(30);

    // 65536 绑定扩展（G39-D6 缺口：bindings 65536）。
    {
        let bytes = region_scan_fixture(65_536, Dist::Dense);
        group.throughput(Throughput::Elements(65_536));
        group.bench_function("dense_65536", |b| {
            b.iter(|| {
                RegionReader::read_snapshot(black_box(&bytes), &DECLS_KIND1).expect("valid region")
            })
        });
    }

    // declsd：D=4096 声明词表 × 10k 条目，条目 kind 4097..=8192 全部未声明 ⇒
    // OLD `any()` 每条目全词表线性扫（O(N×D) 的目标场景，NEW Set 化的对照面）。
    {
        const D: usize = 4096;
        let decls: Vec<BindingDecl> = (1..=D)
            .map(|k| BindingDecl {
                path: Box::leak(format!("/d{k}").into_boxed_str()),
                kind: PayloadTag(k as u16),
            })
            .collect();
        let decls: &'static [BindingDecl] = Box::leak(decls.into_boxed_slice());
        let bytes = region_scan_fixture_kinds(10_000, Dist::Dense, |i| {
            (D as u16) + (i as u16 % (D as u16)) + 1
        });
        group.throughput(Throughput::Elements(10_000));
        group.bench_function("declsd_n10000_d4096", |b| {
            b.iter(|| RegionReader::read_snapshot(black_box(&bytes), decls).expect("valid region"))
        });
    }

    // 读器×写者并发：桥写侧真事务（odd→段→even）全速提交同一背衬，读者
    // lock-free 扫描。churn 臂量「搅动下的读进度」（retries=64，多数成功）；
    // retry1 臂量单次尝试成本（搅动下多为 WriterInProgress/RetryExhausted，
    // 两者都可见不吞错）。写者 RAII 收尾（臂结束停线，禁泄漏线程污染后续臂）。
    struct WriterGuard {
        stop: Arc<AtomicBool>,
        handle: Option<thread::JoinHandle<()>>,
    }
    impl Drop for WriterGuard {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }
    {
        let backing: Arc<dyn RegionBacking> = Arc::new(VecBacking::new(1 << 20));
        let bridge = Arc::new(view_bridge_with_backing(
            view_decls(256),
            Arc::clone(&backing),
        ));
        let stop = Arc::new(AtomicBool::new(false));
        let wbridge = Arc::clone(&bridge);
        let wstop = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            while !wstop.load(Ordering::Relaxed) {
                let _ = wbridge.send_intent(serde_json::json!(1));
            }
        });
        let _writer = WriterGuard {
            stop,
            handle: Some(handle),
        };
        let reader = backing.as_ref();
        group.throughput(Throughput::Elements(256));
        group.bench_function("reader_writer_churn", |b| {
            b.iter(|| {
                match RegionReader::read_lock_free(reader, &DECLS_KIND1, 64) {
                    Ok(r) => black_box(r.values.len()),
                    Err(_) => black_box(0usize),
                };
            })
        });
        group.bench_function("reader_writer_retry1", |b| {
            b.iter(|| {
                match RegionReader::read_lock_free(reader, &DECLS_KIND1, 1) {
                    Ok(r) => black_box(r.values.len()),
                    Err(_) => black_box(0usize),
                };
            })
        });
    }
    group.finish();
}

// ---- effect_push_forms：单条 `push` vs 批量 `push_batch` 的逐条成本（issue#237）----
//
// 两臂在**同一二进制、同一次运行**内对照（对照的是两条代码路径，不是历史基线
// ⇒ 无跨版本漂移）。两臂写进同一个**有限上限**的缓冲（上限远大于批量 ⇒ 只测
// 边界判断路径，不测溢出分支），`Throughput::Elements(k)` 把读数折算成「每条」。
// 期望：批量臂抹掉「每条一次额度判断」，逐条成本随 k 增大而明显下降；单条臂
// 保持票① 的即时硬界（对任意旧 reducer 不可省）。
fn effect_push_forms(c: &mut Criterion) {
    const CAP: usize = 1 << 20;
    let mut group = c.benchmark_group("effect_push_forms");
    for k in [1usize, 4, 16, 64, 256, 1024, 4096] {
        group.throughput(Throughput::Elements(k as u64));
        // 预构建输入：构造成本不计时；两臂共用同一来源、同一元素黑盒策略。
        // 预构建载荷（Effect 非 Clone ⇒ 存载荷、两臂同样构造 Effect）
        let input: Vec<u64> = (0..k as u64).collect();
        let mut buf: skeleton::EffectBuf<u64, Infallible> = skeleton::EffectBuf::new();

        // A：逐条 push（来源 = range）
        group.bench_function(format!("push_range/k{k}"), |b| {
            b.iter(|| {
                buf.clear();
                buf.set_effect_cap(CAP);
                for _ in 0..k {
                    buf.push(black_box(Effect::Emit(0u64)));
                }
                black_box(buf.len())
            })
        });
        // B：push_batch —— **不黑盒整个迭代器**，只在每个产出元素上黑盒（与 A 对称）
        group.bench_function(format!("batch_range/k{k}"), |b| {
            b.iter(|| {
                buf.clear();
                buf.set_effect_cap(CAP);
                buf.push_batch((0..k).map(|_| black_box(Effect::Emit(0u64))));
                black_box(buf.len())
            })
        });
        // C：逐条 push（来源 = 预构建 Vec）
        group.bench_function(format!("push_vec/k{k}"), |b| {
            b.iter(|| {
                buf.clear();
                buf.set_effect_cap(CAP);
                for n in input.iter() {
                    buf.push(black_box(Effect::Emit(*n)));
                }
                black_box(buf.len())
            })
        });
        // D：push_batch（来源 = 同一 Vec）
        group.bench_function(format!("batch_vec/k{k}"), |b| {
            b.iter(|| {
                buf.clear();
                buf.set_effect_cap(CAP);
                buf.push_batch(input.iter().map(|n| black_box(Effect::Emit(*n))));
                black_box(buf.len())
            })
        });
        // E/F：容量不足（每次新建缓冲 ⇒ 含 reserve/分配），两臂同形
        group.bench_function(format!("push_fresh/k{k}"), |b| {
            b.iter(|| {
                let mut fresh: skeleton::EffectBuf<u64, Infallible> = skeleton::EffectBuf::new();
                fresh.set_effect_cap(CAP);
                for _ in 0..k {
                    fresh.push(black_box(Effect::Emit(0u64)));
                }
                black_box(fresh.len())
            })
        });
        group.bench_function(format!("batch_fresh/k{k}"), |b| {
            b.iter(|| {
                let mut fresh: skeleton::EffectBuf<u64, Infallible> = skeleton::EffectBuf::new();
                fresh.set_effect_cap(CAP);
                fresh.push_batch((0..k).map(|_| black_box(Effect::Emit(0u64))));
                black_box(fresh.len())
            })
        });
    }
    group.finish();
}

// ---- effect_compose_forms：旧有界兼容 combine! vs 融合 CombineInto（#235 §四）----
//
// 同一 fixture（子件每拍产 k 条 Run、父层 1:1 上提），只换组合机制：
// `compat` = `combine!`（子件缓冲 + pop/drain/push，走有界兼容路径）；
// `fused`  = `combine_into!`（`MapSink` 直写根 sink，无中间缓冲）。
// 两臂同二进制、同一次运行 ⇒ 差值就是「中间缓冲/分配/搬运」被消除的结构性收益。
#[derive(Clone, Debug, PartialEq)]
struct CompState {
    child: u64,
}

#[derive(Clone, Debug, PartialEq)]
enum CompAction {
    Child(u64),
}

/// 旧写法子件（`Fragment`）：产 k 条 `Run`。
struct CompChild {
    per_action: u64,
}

impl skeleton::Reducer for CompChild {
    type State = u64;
    type Action = u64;
    type Op = Beep;

    fn initial(&self) -> u64 {
        0
    }

    fn reduce(&self, s: &u64, _a: u64, out: &mut EffectWriter<u64, Beep>) -> u64 {
        for i in 0..self.per_action {
            out.push(Effect::Run {
                id: skeleton::EffectId::new(i + 1),
                op: Beep::One,
            });
        }
        *s + 1
    }
}

/// 融合写法子件（`FragmentInto`）：效果**直写 sink**。
struct CompChildInto {
    per_action: u64,
}

impl skeleton::FragmentInto for CompChildInto {
    type State = u64;
    type Action = u64;
    type Op = Beep;

    fn reduce_into<S>(&self, s: &u64, _a: u64, out: &mut S) -> u64
    where
        S: skeleton::EffectSink<Effect<u64, Beep>>,
    {
        for i in 0..self.per_action {
            out.push(Effect::Run {
                id: skeleton::EffectId::new(i + 1),
                op: Beep::One,
            });
        }
        *s + 1
    }
}

struct CompParentCompat {
    per_action: u64,
}

impl skeleton::Reducer for CompParentCompat {
    type State = CompState;
    type Action = CompAction;
    type Op = Beep;

    fn initial(&self) -> CompState {
        CompState { child: 0 }
    }

    fn reduce(
        &self,
        s: &CompState,
        a: CompAction,
        out: &mut EffectWriter<CompAction, Beep>,
    ) -> CompState {
        let frag = skeleton_infra::combine!(
            CompChild {
                per_action: self.per_action,
            },
            CompState.child,
            CompAction::Child,
            lift: |effect: Effect<u64, Beep>,
                   out: &mut EffectWriter<CompAction, Beep>| {
                if let Effect::Run { id, op } = effect {
                    out.push(Effect::Run { id, op });
                }
            }
        );
        skeleton_infra::compose::TreeRoot::new(frag).reduce(s, a, out)
    }
}

struct CompParentFused {
    per_action: u64,
}

impl skeleton::Reducer for CompParentFused {
    type State = CompState;
    type Action = CompAction;
    type Op = Beep;

    fn initial(&self) -> CompState {
        CompState { child: 0 }
    }

    fn reduce(
        &self,
        s: &CompState,
        a: CompAction,
        out: &mut EffectWriter<CompAction, Beep>,
    ) -> CompState {
        skeleton_infra::combine_into!(
            CompChildInto {
                per_action: self.per_action,
            },
            CompState.child,
            CompAction::Child,
            lift: |effect: Effect<u64, Beep>| {
                // 夹具只产 Run；用 `once` 保持零分配（与 combine! 的逐条 push 同形）。
                ::core::iter::once(match effect {
                    Effect::Run { id, op } => Effect::Run { id, op },
                    _ => unreachable!("fixture 只产 Run"),
                })
            }
        )
        .reduce(s, a, out)
    }
}

/// 组合臂解释器：只吞效果（夹具的 `Run` 无副作用）。
struct CompFx;

impl skeleton::EffectRuntime<CompAction, Beep> for CompFx {
    fn run(
        &mut self,
        _effect: Effect<CompAction, Beep>,
        _back: &skeleton::ActionSender<CompAction>,
    ) {
    }
}

/// `legacy` 臂：**旧形态**手写（无上限子缓冲 + pop/push 循环）——即 #235 一段
/// 之前的 `Combine::reduce` 行为，用来回答「加租约后旧路径有没有变慢」。
struct CompParentLegacy {
    per_action: u64,
}

impl skeleton::Reducer for CompParentLegacy {
    type State = CompState;
    type Action = CompAction;
    type Op = Beep;

    fn initial(&self) -> CompState {
        CompState { child: 0 }
    }

    fn reduce(
        &self,
        s: &CompState,
        a: CompAction,
        out: &mut EffectWriter<CompAction, Beep>,
    ) -> CompState {
        let CompAction::Child(n) = a;
        let mut child_out: skeleton::EffectBuf<u64, Beep> = skeleton::EffectBuf::new();
        let child_next = skeleton::Reducer::reduce(
            &CompChild {
                per_action: self.per_action,
            },
            &s.child,
            n,
            &mut skeleton::EffectWriter::from(&mut child_out),
        );
        while let Some(effect) = child_out.pop_front() {
            if let Effect::Run { id, op } = effect {
                out.push(Effect::Run { id, op });
            }
        }
        CompState { child: child_next }
    }
}

fn effect_compose_forms(c: &mut Criterion) {
    let mut group = c.benchmark_group("effect_compose_forms");
    for k in [1u64, 4, 16, 64, 256, 1024] {
        group.throughput(Throughput::Elements(k));
        let compat = SyncStore::new(CompParentCompat { per_action: k }, CompFx);
        for _ in 0..10 {
            compat.dispatch(CompAction::Child(0));
        }
        group.bench_function(format!("compat/k{k}"), |b| {
            b.iter(|| compat.dispatch(black_box(CompAction::Child(0))))
        });
        let legacy = SyncStore::new(CompParentLegacy { per_action: k }, CompFx);
        for _ in 0..10 {
            legacy.dispatch(CompAction::Child(0));
        }
        group.bench_function(format!("legacy/k{k}"), |b| {
            b.iter(|| legacy.dispatch(black_box(CompAction::Child(0))))
        });
        let fused = SyncStore::new(CompParentFused { per_action: k }, CompFx);
        for _ in 0..10 {
            fused.dispatch(CompAction::Child(0));
        }
        group.bench_function(format!("fused/k{k}"), |b| {
            b.iter(|| fused.dispatch(black_box(CompAction::Child(0))))
        });
    }
    group.finish();
}

// ---- effect_compose_matrix：三路径 × 两观察层 × 13 配置（issue#238 P0）----
//
// 三路径同夹具（`src/test_support/compose_matrix_fixture.rs`）：
// `legacy` = 手写路由 + 每层子缓冲 pop/push；`compat` = `combine` + 子缓冲；
// `fused` = `combine_into` 直写根 sink（无中间缓冲/分配/搬运）。
// 两观察层：`reduce_only` 只计纯 `Reducer::reduce`；`dispatch` 走
// `SyncStore::dispatch` 端到端（含运行时队列与效果执行）。
// target 固定 `Target::First`（零 miss）；各配置内三路径相邻计时以压漂移。
// 本组沿用 bench 二进制既有 `CountingAllocator` 全局分配器，与既有臂同条件。
fn effect_compose_matrix(c: &mut Criterion) {
    use compose_matrix_fixture::*;

    /// 矩阵臂解释器：只吞效果（夹具的 `Run` 无副作用）。
    struct MatrixFx;

    impl skeleton::EffectRuntime<Act, Op> for MatrixFx {
        fn run(&mut self, _effect: Effect<Act, Op>, _back: &skeleton::ActionSender<Act>) {}
    }

    let mut group = c.benchmark_group("effect_compose_matrix");
    group
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(2))
        .sample_size(50);
    for cfg in Config::SCREENING {
        for layer in ["reduce_only", "dispatch"] {
            for (path, path_name) in [
                (Path::Legacy, "legacy"),
                (Path::Compat, "compat"),
                (Path::Fused, "fused"),
            ] {
                let id = format!("{layer}/{path_name}/{}", cfg.name());
                match layer {
                    "reduce_only" => with_root!(cfg, path, Target::First, |root, initial| {
                        let act = Act::leaf(cfg, Target::First);
                        let mut out = EffectBuf::<Act, Op>::new();
                        let mut state = initial;
                        for _ in 0..100 {
                            state = Reducer::reduce(
                                &root,
                                &state,
                                act,
                                &mut EffectWriter::from(&mut out),
                            );
                            out.clear();
                        }
                        group.bench_function(id, |b| {
                            b.iter(|| {
                                state = Reducer::reduce(
                                    &root,
                                    black_box(&state),
                                    black_box(act),
                                    &mut EffectWriter::from(&mut out),
                                );
                                out.clear();
                                black_box(&state);
                            })
                        });
                    }),
                    _ => with_root!(cfg, path, Target::First, |root, _initial| {
                        let act = Act::leaf(cfg, Target::First);
                        let store = SyncStore::new(root, MatrixFx);
                        for _ in 0..1000 {
                            store.dispatch(act);
                        }
                        group.bench_function(id, |b| b.iter(|| store.dispatch(black_box(act))));
                        store.close();
                    }),
                }
            }
        }
    }
    group.finish();
}
// ---- compose 分支宽度预算：稳态 dispatch（issue#250）----
//
// unbudgeted（现状，opt-out）vs budgeted（`with_branch_budget`，cap = 每拍产出
// 条数 = 恰界 accepted 路径）同形稳态 dispatch：差价 = `SinkLease::upto` 部分租借
// 的记账成本；unbudgeted 臂同时是「不开预算不加任何操作」的成本证明
// （配 tests/compose_branch_budget.rs 的分配次数恒等断言）。溢出/拒绝面在
// 测试面板（全有或全无语义），不进计时。

struct CompParentBudgeted {
    per_action: u64,
    /// 分支宽度预算（= 每拍产出条数 ⇒ 恰界，不触发拒绝）。
    cap: usize,
}

impl skeleton::Reducer for CompParentBudgeted {
    type State = CompState;
    type Action = CompAction;
    type Op = Beep;

    fn initial(&self) -> CompState {
        CompState { child: 0 }
    }

    fn reduce(
        &self,
        s: &CompState,
        a: CompAction,
        out: &mut EffectWriter<CompAction, Beep>,
    ) -> CompState {
        let frag = skeleton_infra::combine!(
            CompChild {
                per_action: self.per_action,
            },
            CompState.child,
            CompAction::Child,
            lift: |effect: Effect<u64, Beep>,
                   out: &mut EffectWriter<CompAction, Beep>| {
                if let Effect::Run { id, op } = effect {
                    out.push(Effect::Run { id, op });
                }
            }
        )
        .with_branch_budget(self.cap);
        skeleton_infra::compose::TreeRoot::new(frag).reduce(s, a, out)
    }
}

fn compose_branch_budget(c: &mut Criterion) {
    let mut group = c.benchmark_group("compose_branch_budget");
    for k in [1u64, 16, 256] {
        group.throughput(Throughput::Elements(k));
        let plain = SyncStore::new(CompParentCompat { per_action: k }, CompFx);
        for _ in 0..10 {
            plain.dispatch(CompAction::Child(0));
        }
        group.bench_function(format!("unbounded/k{k}"), |b| {
            b.iter(|| plain.dispatch(black_box(CompAction::Child(0))))
        });
        let budgeted = SyncStore::new(
            CompParentBudgeted {
                per_action: k,
                cap: k as usize,
            },
            CompFx,
        );
        for _ in 0..10 {
            budgeted.dispatch(CompAction::Child(0));
        }
        group.bench_function(format!("budgeted/k{k}"), |b| {
            b.iter(|| budgeted.dispatch(black_box(CompAction::Child(0))))
        });
    }
    group.finish();
}

// ---- 池维度⑤：分片偏斜 vs 均匀负载（issue#248 B）----
//
// 量「同池同负载、只变线程分布」的聚合吞吐：uniform = 各线程等量 churn；
// skew = 2 个热线程承担 1/3 的 op 且各持 6 件（> 片留存份额 2 ⇒ 跨片认领与
// 扫片），冷线程各持 1 件。两组总 op 数相同 ⇒ Throughput 直接可比；
// utilization/份额分布的诊断数字由 tests/pool_budget_axes.rs 的 `shard_quotas`
// 断言与 verify 探针承接，bench 只产可比时间面。

const SKEW_OPS_PER_THREAD: usize = 45_000;

fn churn_round_trips(pool: &ObjectPool<Vec<u8>>, hold: usize, ops: usize) {
    let mut handles: Vec<_> = (0..hold).map(|_| pool.acquire()).collect();
    for _ in 0..ops {
        let old = handles.remove(0);
        drop(old);
        let fresh = pool.acquire();
        black_box(&*fresh);
        handles.push(fresh);
    }
    for h in handles {
        drop(h);
    }
}

fn object_pool_shard_skew(c: &mut Criterion) {
    let mut group = c.benchmark_group("object_pool_shard_skew");

    // max=64 / idle_cap=16 ⇒ 8 片：片留存份额 2、宇宙份额 8。hold=6 > 2 ⇒
    // 热线程必走跨片认领 + 扫片（偏斜面的真实成本形态）。
    let uniform = Arc::new(ObjectPool::new(64, 16, || Vec::<u8>::with_capacity(256)));
    let skew = Arc::new(ObjectPool::new(64, 16, || Vec::<u8>::with_capacity(256)));

    let uniform_ops = 8 * SKEW_OPS_PER_THREAD;
    group.throughput(Throughput::Elements(uniform_ops as u64));
    group.bench_function("uniform_t1", |b| {
        b.iter(|| churn_round_trips(&uniform, 1, uniform_ops))
    });
    group.bench_function("uniform_t8", |b| {
        b.iter(|| {
            thread::scope(|s| {
                for _ in 0..8 {
                    let pool = Arc::clone(&uniform);
                    s.spawn(move || churn_round_trips(&pool, 1, SKEW_OPS_PER_THREAD));
                }
            })
        })
    });

    // 偏斜：2 热线程各 60k op、持 6 件；6 冷线程各 40k、持 1 件（总 op 同 t8）。
    group.bench_function("skew_2hot_hold6_t8", |b| {
        b.iter(|| {
            thread::scope(|s| {
                for t in 0..8 {
                    let pool = Arc::clone(&skew);
                    let (ops, hold) = if t < 2 { (60_000, 6) } else { (40_000, 1) };
                    s.spawn(move || churn_round_trips(&pool, hold, ops));
                }
            })
        })
    });

    group.finish();
}

// ---- 池维度⑥：SizeClassPool 借还 + 全局字节轴 opt-in/opt-out（issue#248 C）----
//
// unbudgeted（`new`，opt-out）vs budgeted（`with_byte_budget`，opt-in）同形
// 借还：差价 = 字节轴 try_take/give_back 的原子成本；opt-out 臂同时是「不开
// 全局预算不加任何字节轴操作」的成本证明（配 tests/pool_budget_axes.rs 的
// 零字节读数断言）。

fn size_class_acquire_drop(c: &mut Criterion) {
    let mut group = c.benchmark_group("size_class_acquire_drop");
    group.throughput(Throughput::Elements(1));

    let plain = SizeClassPool::new([256usize, 4096], 8, 4, Vec::<u8>::with_capacity);
    let budgeted = SizeClassPool::with_byte_budget(
        [256usize, 4096],
        8,
        4,
        64 * 1024,
        |buf: &Vec<u8>| buf.capacity(),
        Vec::<u8>::with_capacity,
    );
    // 预热两档各留一件 ⇒ 计时落在「选档 + 复用借还」路径。
    drop(plain.acquire(256));
    drop(plain.acquire(4096));
    drop(budgeted.acquire(256));
    drop(budgeted.acquire(4096));

    group.bench_function("unbudgeted_round_trip", |b| {
        b.iter(|| {
            let buf = plain.acquire(1000); // 向上取整 → 4096 档
            black_box(&*buf);
            drop(buf);
        })
    });
    group.bench_function("budgeted_round_trip", |b| {
        b.iter(|| {
            let buf = budgeted.acquire(1000);
            black_box(&*buf);
            drop(buf);
        })
    });

    group.finish();
}

// ---- issue#251：cache/scheduler 域基准（manifest 回填三组）--------------
//
// 口径同既有臂：CountingAllocator 全局分配器在位（计时含分配原子开销，与
// 本 bench 其余组一致）。昂贵 Hash 键的 contention 对比（修前/修后）走
// `expensive_key_get_t1`（无竞争基线）vs `expensive_key_get_t4`（4 线程）。

/// 昂贵 Hash 探针键（#251）：Hash 做 512 轮乘加混合（~µs 级），入口
/// black_box 防 LLVM 对载荷做常量折叠。
#[derive(Clone, PartialEq, Eq, Debug)]
struct SlowHashKey(u64);

impl std::hash::Hash for SlowHashKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        let mut x = black_box(self.0) ^ 0x9E37_79B9_7F4A_7C15;
        for i in 0..512u64 {
            x = x.wrapping_mul(0x100_0000_01b3).wrapping_add(i);
        }
        x.hash(state);
    }
}

fn cache_hit_miss_insert_evict_ttl(c: &mut Criterion) {
    let mut group = c.benchmark_group("cache_hit_miss_insert_evict_ttl");

    // ① 普通键命中（无竞争基线）：u64 键预播满一窗，get=touch。
    let lru: SyncLruCache<u64, u64> = SyncLruCache::new(1024);
    for k in 0..1024u64 {
        lru.insert(k, k);
    }
    group.throughput(Throughput::Elements(1));
    group.bench_function("hit_u32_t1", |b| {
        b.iter(|| {
            let k = black_box(7u64);
            black_box(lru.get(&k));
        })
    });

    // ② 满插淘汰（容量语义）：恒满窗口内滚动新键 ⇒ 每插必逐 LRU 尾。
    group.throughput(Throughput::Elements(64));
    group.bench_function("insert_evict_t1", |b| {
        b.iter_batched(
            || 0u64,
            |seed| {
                for i in 0..64u64 {
                    lru.insert(seed + 10_000 + i, i);
                }
            },
            BatchSize::PerIteration,
        )
    });

    // ③ TTL 命中：SyncTtlCache 惰性过期检查 + touch（SystemClock 真实取样的
    //    生产口径）。
    let ttl: SyncTtlCache<u64, u64> = SyncTtlCache::new(
        Arc::new(skeleton::clock::SystemClock) as Arc<dyn skeleton::clock::Clock>,
        1024,
    );
    for k in 0..1024u64 {
        ttl.insert(k, k, Duration::from_secs(3600));
    }
    group.bench_function("ttl_hit_t1", |b| {
        b.iter(|| {
            let k = black_box(7u64);
            black_box(ttl.get(&k));
        })
    });

    // ④⑤ 昂贵 Hash 键 contention：键 Hash ~µs 级，t1 = 无竞争基线，t4 = 4 线程
    //   并发查询（各查各键：只哈希+取锁，无 Eq 竞争）。#251 修前 Hash 在锁内
    //   （t4 串行化塌缩），修后 Hash 在锁外（t4 并行）；配对协议见 wave3 回执。
    let slow: Arc<SyncLruCache<SlowHashKey, u64>> = Arc::new(SyncLruCache::new(1024));
    for k in 0..1024u64 {
        slow.insert(SlowHashKey(k), k);
    }
    group.throughput(Throughput::Elements(1));
    group.bench_function("expensive_key_get_t1", |b| {
        // 单次 get/iter：µs 级臂，criterion 内部批量摊薄计时开销。
        b.iter(|| {
            let k = SlowHashKey(black_box(7));
            black_box(slow.get(&k));
        })
    });
    // 每线程 256 次连续查询：摊薄线程创建的一次性开销（~百 µs/iter），让
    // 「Hash 是否串行化」主导读数（256×~2µs Hash ≫ spawn 开销）。
    group.throughput(Throughput::Elements(1024));
    group.bench_function("expensive_key_get_t4", |b| {
        b.iter(|| {
            thread::scope(|s| {
                for t in 0..4u64 {
                    let slow = Arc::clone(&slow);
                    s.spawn(move || {
                        for i in 0..256u64 {
                            let k = SlowHashKey(black_box(t + i));
                            black_box(slow.get(&k));
                        }
                    });
                }
            })
        })
    });

    group.finish();
}

fn scheduler_register_cancel_tick(c: &mut Criterion) {
    let mut group = c.benchmark_group("scheduler_register_cancel_tick");
    // 重 workload：样本 10、测量窗 2s（std-ext bench 同口径；机械盘纪律）。
    group.sample_size(10);
    group.warm_up_time(Duration::from_secs(1));
    group.measurement_time(Duration::from_secs(2));
    group.throughput(Throughput::Elements(1000));

    // ① 注册+取消+清扫：1k 远期任务注册 → 全量取消（O(1) 惰性墓碑）→ tick
    //   触发阈值压实（墓碑 ×4 ≥ 堆条目 ⇒ 全量重建）。
    group.bench_function("register_cancel_burst_1k", |b| {
        b.iter_batched(
            || Scheduler::new(Arc::new(skeleton::clock::MockClock::new())),
            |sched| {
                let mut handles = Vec::with_capacity(1000);
                for _ in 0..1000 {
                    handles.push(
                        sched
                            .try_after(Duration::from_secs(3600), || {})
                            .expect("未关闸注册必成"),
                    );
                }
                for h in &handles {
                    assert!(h.cancel(), "首次取消必成");
                }
                drop(handles);
                let fired = sched.tick();
                assert_eq!(fired, 0, "远期 deadline ⇒ 零点火");
                assert_eq!(sched.live_registrations(), 0, "取消即退役");
                assert!(
                    sched.next_deadline().is_none(),
                    "全墓碑 ⇒ 一次压实清空（对修前/修后二进制同代码可编）"
                );
            },
            BatchSize::PerIteration,
        )
    });

    // ② 注册+点火：1k 零延迟任务注册 → tick 全量点火（回调空体）。
    group.bench_function("fire_burst_1k", |b| {
        b.iter_batched(
            || Scheduler::new(Arc::new(skeleton::clock::MockClock::new())),
            |sched| {
                for _ in 0..1000 {
                    sched
                        .try_after(Duration::ZERO, || {})
                        .expect("未关闸注册必成")
                        .detach();
                }
                let fired = sched.tick();
                assert_eq!(fired, 1000, "零延迟任务全量点火");
                assert!(
                    sched.next_deadline().is_none(),
                    "点火即出堆（对修前/修后二进制同代码可编）"
                );
            },
            BatchSize::PerIteration,
        )
    });

    group.finish();
}

fn scheduler_worker_mode(c: &mut Criterion) {
    let mut group = c.benchmark_group("scheduler_worker_mode");
    group.sample_size(10);
    group.warm_up_time(Duration::from_secs(1));
    group.measurement_time(Duration::from_secs(2));
    group.throughput(Throughput::Elements(1000));

    // 活 worker 面注册：1k 短延迟任务注册（worker 在后台真实点火，竞争
    // 状态锁的面）——生产形态「注册打在运行中的调度器上」的吞吐口径。
    group.bench_function("enqueue_with_live_worker_1k", |b| {
        b.iter_batched(
            || {
                let sched = Arc::new(Scheduler::new(Arc::new(skeleton::clock::SystemClock)));
                let worker = sched.spawn_worker();
                (sched, worker)
            },
            |(sched, _worker)| {
                for _ in 0..1000 {
                    sched
                        .try_after(Duration::from_millis(1), || {})
                        .expect("未关闸注册必成")
                        .detach();
                }
                // 常规句柄随例行返回值在计时区段外析构（停本 worker，不 join）。
            },
            BatchSize::PerIteration,
        )
    });

    group.finish();
}

// ---- issue#256：九大性能域缺失基准（九组新 + reject 组两臂）--------------
//
// 口径同既有臂：CountingAllocator 全局分配器在位（计时含每分配 4 次 Relaxed
// 原子 RMW + 每释放 3 次，2026-12-14 #276 实测口径修订——旧注「2 次」漏计
// peak fetch_max 与 allocs/total 两个计数器；与 alloc_atomics 上界臂可比）。
// **本节只产数据**：阈值与回归判据归
// perf.yml 滚动基线；全部为首次基线，无 OLD↔NEW 配对对象——不做 before/after
// 结论（统一测量协议第 2/5 条）。竞争臂统一用持久 ThreadPool（协议第 4 条：
// 线程创建成本单列为 thread_spawn_join_cost 臂，不污染临界区读数）。
// drain 深度扩展（每拍 1..4096 条效果）已由 effect_batch_forward 覆盖，本节
// 不重复——syncstore 缺口收敛为「满队列排空」与「关闭竞争」。

/// 满队列臂载荷：`Work` 每拍推一条 Run 效果；`Pause` 在 reduce 内阻塞在受控
/// 停顿（排空者夺租约后停在里面，生产者得以把队列装满）。
struct GateReducer {
    gate: Mutex<mpsc::Receiver<()>>,
    entered: Mutex<mpsc::Sender<()>>,
}

#[derive(Clone, Copy)]
enum GateAct {
    Pause,
    Work,
}

impl skeleton::Reducer for GateReducer {
    type State = u64;
    type Action = GateAct;
    type Op = Beep;

    fn initial(&self) -> u64 {
        0
    }

    fn reduce(&self, s: &u64, a: GateAct, out: &mut EffectWriter<GateAct, Beep>) -> u64 {
        match a {
            GateAct::Pause => {
                self.entered.lock().expect("entered lock").send(()).ok();
                // 阻塞在 reduce 内 = 排空租约持有者停帧；队列由生产者填充。
                self.gate.lock().expect("gate lock").recv().expect("gate");
                s + 1
            }
            GateAct::Work => {
                out.push(Effect::Run {
                    id: skeleton::EffectId::new(*s + 1),
                    op: Beep::One,
                });
                s + 1
            }
        }
    }
}

fn syncstore_drain_saturation(c: &mut Criterion) {
    let mut group = c.benchmark_group("syncstore_drain_saturation");
    group.sample_size(20);
    group.warm_up_time(Duration::from_millis(400));
    group.measurement_time(Duration::from_secs(1));

    // ① 满队列排空（多生产者装载、暂停者持租约、放行后排空）：容量 64 的
    //    store。setup（不计时）：排空者 dispatch(Pause) 夺租约并阻塞在
    //    reduce 内 → 4 生产者 try_dispatch(Work) 装到 Full 后退出。计时 =
    //    放行闸 → 排空环把队列里 64 条待办（各带一件 Run 效果）全部清完
    //    （Pause 条返回即排空完成）。
    group.throughput(Throughput::Elements(64));
    group.bench_function("full_queue_drain_t4", |b| {
        b.iter_batched(
            || {
                let (gate_tx, gate_rx) = mpsc::channel();
                let (entered_tx, entered_rx) = mpsc::channel();
                let store = Arc::new(SyncStore::new(
                    GateReducer {
                        gate: Mutex::new(gate_rx),
                        entered: Mutex::new(entered_tx),
                    },
                    NullGateFx,
                ));
                store.set_capacity(64);
                let (done_tx, done_rx) = mpsc::channel();
                let store_for_pause = Arc::clone(&store);
                let pause_thread = thread::spawn(move || {
                    store_for_pause.dispatch(GateAct::Pause);
                    done_tx.send(()).expect("done signal");
                });
                entered_rx.recv().expect("排空者必须进入受控停顿");
                let store_for_fill = Arc::clone(&store);
                thread::scope(|s| {
                    for _ in 0..4 {
                        let st = Arc::clone(&store_for_fill);
                        s.spawn(move || {
                            loop {
                                match st.try_dispatch(GateAct::Work) {
                                    AdmissionOutcome::Accepted => continue,
                                    AdmissionOutcome::Full => break,
                                    AdmissionOutcome::Closed => panic!("bench store 不闭门"),
                                }
                            }
                        });
                    }
                });
                assert_eq!(store.pending_actions(), 64, "装载必须打满（装置闸）");
                (store, gate_tx, done_rx, pause_thread)
            },
            |(store, gate_tx, done_rx, pause_thread)| {
                gate_tx.send(()).expect("release gate");
                done_rx.recv().expect("drain completion");
                pause_thread.join().expect("pause thread");
                assert_eq!(store.pending_actions(), 0, "放行后必须排空（装置闸）");
                // JoinHandle 被 join 消费，不回传；store 移出计时窗析构。
                (store, gate_tx, done_rx)
            },
            BatchSize::PerIteration,
        )
    });

    // ② 关闭竞争：4 生产者持续 try_dispatch（Full 即让位重试），计时 =
    //    close() + close_wait_timeout(5s)——闭门翻转 + 等租约释放 + 队列清空。
    group.throughput(Throughput::Elements(1));
    group.bench_function("close_wait_contention_t4", |b| {
        b.iter_batched(
            || {
                let store = Arc::new(SyncStore::new(Hit, NullFx));
                store.set_capacity(256);
                for _ in 0..1_000u64 {
                    store.dispatch(0);
                    if store.pending_actions() == 0 {
                        break;
                    }
                }
                let producers_stop = Arc::new(AtomicBool::new(false));
                let handles: Vec<_> = (0..4)
                    .map(|_| {
                        let st = Arc::clone(&store);
                        let stop = Arc::clone(&producers_stop);
                        thread::spawn(move || {
                            while !stop.load(Ordering::Acquire) {
                                match st.try_dispatch(1u64) {
                                    AdmissionOutcome::Accepted => {}
                                    AdmissionOutcome::Full => std::thread::yield_now(),
                                    AdmissionOutcome::Closed => break,
                                }
                            }
                        })
                    })
                    .collect();
                (store, producers_stop, handles)
            },
            |(store, stop, handles)| {
                store.close();
                assert_eq!(
                    store.close_wait_timeout(Duration::from_secs(5)),
                    CloseWaitOutcome::Drained,
                    "竞争关闭必须在时限内排空至静止（装置闸）"
                );
                stop.store(true, Ordering::Release);
                for h in handles {
                    h.join().expect("producer thread");
                }
                // JoinHandle 被 join 消费，不回传；store 移出计时窗析构。
                (store, stop)
            },
            BatchSize::PerIteration,
        )
    });

    // ③ 关闭基线（空转 store）：同②形态去掉生产者——隔离「闭门翻转 + 静止
    //    判定」本身与「竞争排空」两份成本。
    group.bench_function("close_wait_idle_t1", |b| {
        b.iter_batched(
            || {
                let store = SyncStore::new(Hit, NullFx);
                store.close();
                store
            },
            |store| {
                assert_eq!(
                    store.close_wait_timeout(Duration::from_secs(5)),
                    CloseWaitOutcome::Drained
                );
                store
            },
            BatchSize::PerIteration,
        )
    });

    group.finish();
}

// ---- threadpool：scheduling / resize / retirement（reject 两臂并入既有组）--

fn thread_pool_scheduling(c: &mut Criterion) {
    let mut group = c.benchmark_group("thread_pool_scheduling");
    group.throughput(Throughput::Elements(1));
    group.sample_size(20);
    group.warm_up_time(Duration::from_millis(300));
    group.measurement_time(Duration::from_secs(1));

    // ① 空闲池单 worker 提交：worker 已 park ⇒ 读数 = 入队 + 唤醒成本。
    //    每迭代独立空池（提交不消耗——跨迭代堆积会撞队列上限，装置失真）。
    //    守卫从计时闭包**返回**（criterion PerIteration 对 input 在计时窗内
    //    析构——guard 内含池 shutdown/join，必须移出计时窗，下同）。
    group.bench_function("idle_submit_t1", |b| {
        b.iter_batched(
            || {
                let pool = ThreadPool::new(ThreadPoolTuning::new(1, 1, 1024));
                pool.execute(|| {}).expect("warm task queued");
                while pool.metrics().completed < 1 {
                    std::thread::yield_now();
                }
                PoolGuard(pool, Arc::new(AtomicBool::new(false)))
            },
            |guard| {
                guard.0.execute(|| {}).expect("idle pool accepts");
                guard
            },
            BatchSize::PerIteration,
        )
    });

    // ② 繁忙池提交：4 worker 全被闸任务占住 ⇒ 读数 = 纯入队路径（无唤醒）。
    // ③ 队列饱和批量：同②形态一次批量提交 256 条 ⇒ 饱和形态的提交吞吐
    //    口径（队列上限 1024 容得下单迭代批量；跨迭代不复用池）。
    for (name, batch) in [("busy_submit_t4", 1usize), ("saturating_batch_256", 256)] {
        group.throughput(Throughput::Elements(batch as u64));
        group.bench_function(name, |b| {
            b.iter_batched(
                || {
                    let pool = ThreadPool::new(ThreadPoolTuning::new(4, 4, 1024));
                    let release = Arc::new(AtomicBool::new(false));
                    for _ in 0..4 {
                        let gate = Arc::clone(&release);
                        pool.execute(move || {
                            while !gate.load(Ordering::Acquire) {
                                std::thread::sleep(Duration::from_millis(1));
                            }
                        })
                        .expect("gate task queued");
                    }
                    while pool.metrics().busy < 4 {
                        std::thread::yield_now();
                    }
                    PoolGuard(pool, release)
                },
                |guard| {
                    for _ in 0..batch {
                        guard.0.execute(|| {}).expect("queue has room");
                    }
                    guard
                },
                BatchSize::PerIteration,
            )
        });
    }

    // ④ 线程创建成本（协议第 4 条单列指标）：spawn + join 空线程一次。
    group.throughput(Throughput::Elements(1));
    group.bench_function("thread_spawn_join_cost", |b| {
        b.iter(|| {
            thread::scope(|s| {
                s.spawn(|| {}).join().expect("noop thread");
            })
        })
    });

    group.finish();
}

fn thread_pool_resize(c: &mut Criterion) {
    let mut group = c.benchmark_group("thread_pool_resize");
    group.throughput(Throughput::Elements(1));
    group.sample_size(30);
    group.warm_up_time(Duration::from_millis(300));
    group.measurement_time(Duration::from_secs(1));

    // 四臂同形态：计时 = 一次 pool.resize(tuning) 调用（装置闸断言目标形态
    // 生效；扩缩方向 × 空闲/繁忙 2×2）。
    let up = ThreadPoolTuning::new(8, 8, 64);
    let down = ThreadPoolTuning::new(2, 2, 64);

    // 空闲扩容：1→8（worker 逐个创建的同步段在 resize 调用内）。
    group.bench_function("idle_up_1to8", |b| {
        b.iter_batched(
            || {
                let pool = ThreadPool::new(ThreadPoolTuning::new(1, 1, 64));
                pool.execute(|| {}).expect("warm");
                while pool.metrics().completed < 1 {
                    std::thread::yield_now();
                }
                pool
            },
            |pool| {
                pool.resize(up).expect("resize up");
                assert_eq!(pool.metrics().core, 8, "resize 目标形态必须生效（装置闸）");
                pool
            },
            BatchSize::PerIteration,
        )
    });

    // 空闲缩容：8→2（超额 worker 退役；resize 调用本身不等其退出）。
    group.bench_function("idle_down_8to2", |b| {
        b.iter_batched(
            || {
                let pool = ThreadPool::new(ThreadPoolTuning::new(8, 8, 64));
                pool.execute(|| {}).expect("warm");
                while pool.metrics().completed < 1 {
                    std::thread::yield_now();
                }
                pool
            },
            |pool| {
                pool.resize(down).expect("resize down");
                assert_eq!(pool.metrics().core, 2, "resize 目标形态必须生效（装置闸）");
                pool
            },
            BatchSize::PerIteration,
        )
    });

    // 繁忙扩容/缩容：4 worker 全被闸任务占住时 resize（缩容语义 = 超额
    // worker 跑完当前任务后退役；计时只含 resize 调用，不含闸任务收尾）。
    for (name, target) in [("busy_up_4to8", up), ("busy_down_4to2", down)] {
        group.bench_function(name, |b| {
            b.iter_batched(
                || {
                    let pool = ThreadPool::new(ThreadPoolTuning::new(4, 4, 64));
                    let release = Arc::new(AtomicBool::new(false));
                    for _ in 0..4 {
                        let gate = Arc::clone(&release);
                        pool.execute(move || {
                            while !gate.load(Ordering::Acquire) {
                                std::thread::sleep(Duration::from_millis(1));
                            }
                        })
                        .expect("gate task queued");
                    }
                    while pool.metrics().busy < 4 {
                        std::thread::yield_now();
                    }
                    (pool, release)
                },
                |(pool, release)| {
                    pool.resize(target).expect("resize under load");
                    assert_eq!(
                        pool.metrics().core,
                        target.core,
                        "resize 目标形态必须生效（装置闸）"
                    );
                    release.store(true, Ordering::Release);
                    (pool, release)
                },
                BatchSize::PerIteration,
            )
        });
    }

    group.finish();
}

fn thread_pool_retirement(c: &mut Criterion) {
    let mut group = c.benchmark_group("thread_pool_retirement");
    group.throughput(Throughput::Elements(1));
    group.sample_size(30);
    group.warm_up_time(Duration::from_millis(300));
    group.measurement_time(Duration::from_secs(1));

    // ① 空闲退役：shutdown + join，无在途任务 ⇒ 读数 = 通知 + 收尸。
    group.bench_function("shutdown_join_idle", |b| {
        b.iter_batched(
            || {
                let pool = ThreadPool::new(ThreadPoolTuning::new(4, 4, 64));
                pool.execute(|| {}).expect("warm");
                while pool.metrics().completed < 1 {
                    std::thread::yield_now();
                }
                pool
            },
            |pool| {
                pool.shutdown();
                pool.join();
            },
            BatchSize::PerIteration,
        )
    });

    // ② 排空后退役：256 条任务已被 worker 消化完再 shutdown（队列空、
    //    worker 回 park）——「优雅停机在排空完成后」的对照基线。
    group.bench_function("shutdown_join_drained", |b| {
        b.iter_batched(
            || {
                let pool = ThreadPool::new(ThreadPoolTuning::new(4, 4, 1024));
                for _ in 0..256 {
                    pool.execute(|| {}).expect("task queued");
                }
                while pool.metrics().completed < 256 {
                    std::thread::yield_now();
                }
                pool
            },
            |pool| {
                pool.shutdown();
                pool.join();
            },
            BatchSize::PerIteration,
        )
    });

    group.finish();
}

// ---- viewbridge：malformed 输入失败路径（性能测量与正确性判别分离）------
//
// 每臂在**计时区段外**（本 fn 体内一次性）断言期望的 RegionError 变体
// （正确性判别），计时闭包只测 read_snapshot 失败路径本身。字节补丁全部用
// region_layout 公共常量定位，无裸偏移。

fn view_malformed_inputs(c: &mut Criterion) {
    use view_region_fixture::{DECLS_KIND1, Dist, region_scan_fixture};

    let mut group = c.benchmark_group("view_malformed_inputs");
    group.throughput(Throughput::Elements(1_000));
    group.warm_up_time(Duration::from_millis(300));
    group.measurement_time(Duration::from_secs(1));
    group.sample_size(30);

    let decls = &DECLS_KIND1[..];
    let valid = region_scan_fixture(1_000, Dist::Dense);

    // 截断（头不足 / 尾截）。
    let head_cut = &valid[..HEADER_LEN / 2];
    assert!(matches!(
        RegionReader::read_snapshot(head_cut, decls),
        Err(RegionError::Truncated { .. })
    ));
    group.bench_function("truncated_header", |b| {
        b.iter(|| {
            assert!(matches!(
                RegionReader::read_snapshot(black_box(head_cut), decls),
                Err(RegionError::Truncated { .. })
            ));
        })
    });

    // 尾截：切在索引区之后的段区中点 ⇒ 必有某条目的段字节缺失（Truncated）。
    // （只切 1 字节会落在段间 padding 上，读取仍然成功——装置闸在此钉住。）
    let index_end = HEADER_LEN + 1_000 * ENTRY_LEN;
    let tail_cut = &valid[..(index_end + valid.len()) / 2];
    assert!(matches!(
        RegionReader::read_snapshot(tail_cut, decls),
        Err(RegionError::Truncated { .. })
    ));
    group.bench_function("truncated_tail", |b| {
        b.iter(|| {
            assert!(matches!(
                RegionReader::read_snapshot(black_box(tail_cut), decls),
                Err(RegionError::Truncated { .. })
            ));
        })
    });

    // 序列奇数（写事务进行中形态）：发布序列字节补成 odd。
    let mut seq_odd = valid.clone();
    seq_odd[OFFSET_PUBLISH_SEQ..OFFSET_PUBLISH_SEQ + 8].copy_from_slice(&7u64.to_le_bytes());
    assert!(matches!(
        RegionReader::read_snapshot(&seq_odd, decls),
        Err(RegionError::WriterInProgress { sequence: 7 })
    ));
    group.bench_function("seq_odd_writer_in_progress", |b| {
        b.iter(|| {
            assert!(matches!(
                RegionReader::read_snapshot(black_box(&seq_odd), decls),
                Err(RegionError::WriterInProgress { .. })
            ));
        })
    });

    // 未知 kind ×1000（跳过+计数+resync 路径——不是整区失败）。
    let mut unknown = valid.clone();
    for i in 0..1_000usize {
        let at = HEADER_LEN + ENTRY_LEN * i + ENTRY_OFFSET_KIND;
        unknown[at..at + 2].copy_from_slice(&0xFFFFu16.to_le_bytes());
    }
    let read = RegionReader::read_snapshot(&unknown, decls).expect("未知 kind 走跳过路径");
    assert_eq!(read.values.len(), 0, "全部条目 kind 未知 ⇒ 零解出");
    assert!(read.needs_resync, "未知 kind 必须置 resync 提示");
    group.bench_function("unknown_kind_1k", |b| {
        b.iter(|| RegionReader::read_snapshot(black_box(&unknown), decls).expect("skip path"))
    });

    // 越界段：首条目 offset 指到字节尾之外（结构损坏 Malformed）。
    let mut oob = valid.clone();
    let at = HEADER_LEN + ENTRY_OFFSET_OFFSET;
    let oob_len = oob.len() as u64;
    oob[at..at + 8].copy_from_slice(&oob_len.to_le_bytes());
    // 越界段语义如实记录：几何可表示（对齐、≥index_end）但字节缺失 ⇒ 走
    // Truncated{need,got}（read.rs 几何闸只有 Malformed 的三条：不对齐/
    // 落进 Header/Index/算术溢出——越界读数归 Truncated）。
    assert!(matches!(
        RegionReader::read_snapshot(&oob, decls),
        Err(RegionError::Truncated { .. })
    ));
    group.bench_function("segment_out_of_bounds", |b| {
        b.iter(|| {
            assert!(matches!(
                RegionReader::read_snapshot(black_box(&oob), decls),
                Err(RegionError::Truncated { .. })
            ));
        })
    });

    // 段与索引区重叠：第 2 条目 offset 改指索引区内（几何闸 Malformed
    // "segment overlaps header/index"——条目间重叠读侧不判，如实记录）。
    let mut overlap = valid.clone();
    let at2 = HEADER_LEN + ENTRY_LEN + ENTRY_OFFSET_OFFSET;
    overlap[at2..at2 + 8].copy_from_slice(&8u64.to_le_bytes());
    assert!(matches!(
        RegionReader::read_snapshot(&overlap, decls),
        Err(RegionError::Malformed {
            detail: "segment overlaps header/index"
        })
    ));
    group.bench_function("segment_overlaps_index", |b| {
        b.iter(|| {
            assert!(matches!(
                RegionReader::read_snapshot(black_box(&overlap), decls),
                Err(RegionError::Malformed { .. })
            ));
        })
    });

    // 合法基线臂：同尺寸 valid 区域的成功读取（失败臂的对照锚）。
    group.bench_function("valid_1k_baseline", |b| {
        b.iter(|| RegionReader::read_snapshot(black_box(&valid), decls).expect("valid region"))
    });

    group.finish();
}

// ---- journal：flush（含 sync 屏障）/ replay / recovery / 故障注入 --------
// G06 预注册（2026-12-15）：flush/noflush 三档同形臂（C1 sync 屏障逐档独立）
// + replay 10k/100k 梯度（C2 scaling）——臂参数（记录三档 label/行宽、夹具
// 规模、seed-if-missing + 行数校验）照预注册单 P-10 表逐项钉死。

fn journal_flush_replay_recovery(c: &mut Criterion) {
    // 临时件归 crate 构建隔离目录，禁系统 TEMP/用户目录（journal_append_line
    // 同款纪律）。
    let dir = Path::new("../../target-iso/bench-journal-256");
    std::fs::create_dir_all(dir).expect("mkdir target-iso/bench-journal-256");
    let mut group = c.benchmark_group("journal_flush_replay_recovery");
    group.sample_size(20);
    group.warm_up_time(Duration::from_millis(300));
    group.measurement_time(Duration::from_secs(1));

    let small = BenchAction {
        id: 1,
        label: "bench".to_string(),
    };
    let large = BenchAction {
        id: 2,
        label: "x".repeat(512),
    };
    // medium 档（G06 P-10：label "m"×64，≈86B/行）——三档同形臂的中间档。
    let medium = BenchAction {
        id: 3,
        label: "m".repeat(64),
    };

    // ① 追加+flush（小记录）：flush = BufWriter flush + sync_all——**含真
    //    fsync 屏障**（机械盘 ms 级；「flush 点=持久点」语义的实测成本）。
    //    append 单独成本已有 journal_append_line 基线，两臂之差可归因 flush。
    let hot_path = dir.join("flush-small.jsonl");
    let _ = std::fs::remove_file(&hot_path);
    let mut hot =
        JsonlJournal::<BenchAction, BenchState>::create(&hot_path).expect("create hot journal");
    group.throughput(Throughput::Elements(1));
    group.bench_function("append_flush_small_hot", |b| {
        b.iter(|| {
            hot.append_action(black_box(&small)).expect("append ok");
            hot.flush().expect("flush ok");
        })
    });
    hot.flush().expect("final flush");
    drop(hot);
    let _ = std::fs::remove_file(&hot_path);

    // ①' G06 新增（C1 同形对）：medium/large flush 侧 + small/medium/large
    //    noflush 侧——同 ① 的 harness 形状，flush 开关为唯一差异变量
    //    （noflush = 纯缓冲 append，不落 sync 屏障）。
    {
        let mut add_append_hot_arm = |name: &str, action: &BenchAction, flush: bool| {
            let path = dir.join(format!("{name}.jsonl"));
            let _ = std::fs::remove_file(&path);
            let mut j =
                JsonlJournal::<BenchAction, BenchState>::create(&path).expect("create hot journal");
            group.throughput(Throughput::Elements(1));
            group.bench_function(name, |b| {
                b.iter(|| {
                    j.append_action(black_box(action)).expect("append ok");
                    if flush {
                        j.flush().expect("flush ok");
                    }
                })
            });
            j.flush().expect("final flush");
            drop(j);
            let _ = std::fs::remove_file(&path);
        };
        add_append_hot_arm("append_flush_medium_hot", &medium, true);
        add_append_hot_arm("append_flush_large_hot", &large, true);
        add_append_hot_arm("append_noflush_small_hot", &small, false);
        add_append_hot_arm("append_noflush_medium_hot", &medium, false);
        add_append_hot_arm("append_noflush_large_hot", &large, false);
    }

    // ② 批量追加+一次 flush：100 条摊一次 sync 屏障（批量持久化口径）。
    let batch_path = dir.join("flush-batch.jsonl");
    let _ = std::fs::remove_file(&batch_path);
    let mut batch =
        JsonlJournal::<BenchAction, BenchState>::create(&batch_path).expect("create batch journal");
    group.throughput(Throughput::Elements(100));
    group.bench_function("append_flush_batch_100", |b| {
        b.iter(|| {
            for _ in 0..100 {
                batch.append_action(black_box(&small)).expect("append ok");
            }
            batch.flush().expect("flush ok");
        })
    });
    batch.flush().expect("final flush");
    drop(batch);
    let _ = std::fs::remove_file(&batch_path);

    // 预建 replay 夹具（计时区段外）：1k 小记录 / 1k 大记录 / 1k+截断尾。
    let seed = |path: &Path, action: &BenchAction| {
        let _ = std::fs::remove_file(path);
        let mut j = JsonlJournal::<BenchAction, BenchState>::create(path).expect("seed journal");
        for _ in 0..1_000 {
            j.append_action(action).expect("seed append");
        }
        j.flush().expect("seed flush");
        drop(j);
    };
    let replay_small_path = dir.join("replay-small.jsonl");
    seed(&replay_small_path, &small);
    let replay_large_path = dir.join("replay-large.jsonl");
    seed(&replay_large_path, &large);
    let truncated_path = dir.join("recovery-tail.jsonl");
    seed(&truncated_path, &small);
    {
        // 尾部截断：append 半行（ BufWriter 缓冲直接裸写半条 JSON）。
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&truncated_path)
            .expect("open tail");
        std::io::Write::write_all(&mut f, b"{\"id\":999,\"label\":\"trunc").expect("half line");
    }

    // 正确性判别（计时区段外一次）：open+replay 能数出 1k；截断残尾语义按
    // journal.rs 测试钉死（无 \n 残行 = 恢复面静默跳过、恰见完整序列，不报
    // Corrupt）。
    let count_replay = |path: &Path| -> (u64, u64) {
        let j = JsonlJournal::<BenchAction, BenchState>::open(path, 1).expect("open");
        let replay = j.replay().expect("replay open");
        let mut ok = 0u64;
        let mut err = 0u64;
        for item in replay {
            if item.is_ok() {
                ok += 1;
            } else {
                err += 1;
            }
        }
        (ok, err)
    };
    assert_eq!(count_replay(&replay_small_path), (1_000, 0));
    assert_eq!(count_replay(&replay_large_path), (1_000, 0));
    assert_eq!(
        count_replay(&truncated_path),
        (1_000, 0),
        "截断残尾必须静默跳过（恢复面语义，正确性判别）"
    );

    // replay 梯度夹具（G06 P-10：10k≈220KB / 100k≈2.2MB）：独立持久 fixture
    // 目录 seed-if-missing + 行数校验（复用判据 = 行数恰符且零错误行）——
    // 夹具跨 invocation 缓存复用，免每轮重写 2.2MB 机械盘 IO；不随组末
    // remove_dir_all 清理（transient 目录只收上方各臂临时件）。
    let fixture_dir = Path::new("../../target-iso/bench-journal-256-fixtures");
    std::fs::create_dir_all(fixture_dir).expect("mkdir replay fixture dir");
    let seed_if_valid = |path: &Path, count: u64, action: &BenchAction| {
        if path.exists() && count_replay(path) == (count, 0) {
            return;
        }
        let _ = std::fs::remove_file(path);
        let mut j = JsonlJournal::<BenchAction, BenchState>::create(path).expect("seed journal");
        for _ in 0..count {
            j.append_action(action).expect("seed append");
        }
        j.flush().expect("seed flush");
        drop(j);
        assert_eq!(count_replay(path), (count, 0), "replay fixture 行数校验");
    };
    let replay_10k_path = fixture_dir.join("replay-10k-small.jsonl");
    seed_if_valid(&replay_10k_path, 10_000, &small);
    let replay_100k_path = fixture_dir.join("replay-100k-small.jsonl");
    seed_if_valid(&replay_100k_path, 100_000, &small);

    group.throughput(Throughput::Elements(1_000));
    group.bench_function("replay_1k_small_records", |b| {
        b.iter(|| {
            let j = JsonlJournal::<BenchAction, BenchState>::open(black_box(&replay_small_path), 1)
                .expect("open");
            let replay = j.replay().expect("replay open");
            let mut n = 0u64;
            for item in replay {
                assert!(item.is_ok(), "有效日志不得报错");
                n += 1;
            }
            assert_eq!(n, 1_000);
        })
    });
    group.throughput(Throughput::Elements(10_000));
    group.bench_function("replay_10k_small_records", |b| {
        b.iter(|| {
            let j = JsonlJournal::<BenchAction, BenchState>::open(black_box(&replay_10k_path), 1)
                .expect("open");
            let replay = j.replay().expect("replay open");
            let mut n = 0u64;
            for item in replay {
                assert!(item.is_ok(), "有效日志不得报错");
                n += 1;
            }
            assert_eq!(n, 10_000);
        })
    });
    group.throughput(Throughput::Elements(100_000));
    group.bench_function("replay_100k_small_records", |b| {
        b.iter(|| {
            let j = JsonlJournal::<BenchAction, BenchState>::open(black_box(&replay_100k_path), 1)
                .expect("open");
            let replay = j.replay().expect("replay open");
            let mut n = 0u64;
            for item in replay {
                assert!(item.is_ok(), "有效日志不得报错");
                n += 1;
            }
            assert_eq!(n, 100_000);
        })
    });

    group.bench_function("replay_1k_large_records", |b| {
        b.iter(|| {
            let j = JsonlJournal::<BenchAction, BenchState>::open(black_box(&replay_large_path), 1)
                .expect("open");
            let replay = j.replay().expect("replay open");
            let mut n = 0u64;
            for item in replay {
                assert!(item.is_ok(), "有效日志不得报错");
                n += 1;
            }
            assert_eq!(n, 1_000);
        })
    });

    // 恢复面：崩溃残尾（无 \n 半行）的 open+replay——残尾边界检测成本进
    // 读数（语义判别见上：残行静默跳过、恰见 1k 完整记录）。
    group.bench_function("recovery_tail_torn_1k", |b| {
        b.iter(|| {
            let j = JsonlJournal::<BenchAction, BenchState>::open(black_box(&truncated_path), 1)
                .expect("open");
            let replay = j.replay().expect("replay open");
            let mut n = 0u64;
            for item in replay {
                assert!(item.is_ok(), "残尾恢复面不得报错（装置闸）");
                n += 1;
            }
            assert_eq!(n, 1_000);
        })
    });

    // 故障注入成本：超限记录的拒绝路径（create_with_limit + 大记录 →
    // RecordTooLarge；正确性判别在首次调用时由 assert 钉住）。
    let limit_path = dir.join("fault-limit.jsonl");
    let _ = std::fs::remove_file(&limit_path);
    let mut limited = JsonlJournal::<BenchAction, BenchState>::create_with_limit(&limit_path, 128)
        .expect("create limited journal");
    limited.append_action(&large).expect_err("超限必拒");
    group.throughput(Throughput::Elements(1));
    group.bench_function("append_record_too_large_err", |b| {
        b.iter(|| {
            assert!(matches!(
                limited.append_action(black_box(&large)),
                Err(JournalError::RecordTooLarge { .. })
            ));
        })
    });
    drop(limited);
    let _ = std::fs::remove_file(&limit_path);

    // 冷文件：create + append + flush 一次（含文件创建；同路径复用，删除在
    // setup 不计时——机械盘纪律：不每迭代制造新文件名）。
    let cold_path = dir.join("cold.jsonl");
    group.bench_function("cold_create_append_flush", |b| {
        b.iter_batched(
            || {
                let _ = std::fs::remove_file(&cold_path);
            },
            |_| {
                let mut j = JsonlJournal::<BenchAction, BenchState>::create(&cold_path)
                    .expect("create cold journal");
                j.append_action(black_box(&small)).expect("append ok");
                j.flush().expect("flush ok");
                j
            },
            BatchSize::PerIteration,
        )
    });
    let _ = std::fs::remove_file(&cold_path);

    group.finish();
    let _ = std::fs::remove_dir_all(dir);
}

// ---- cache：持久线程池竞争臂 + Hash/Eq/V::clone 锁内边界分账 --------------
//
// D-251-1 锁内边界如实记录：SyncLruCache::get 返回 Option<V>（V::clone 在
// 锁内）；Eq 比较发生在锁内；Hash 已在锁外（#251 修后）。本组分账：
//   expensive_hash_*（Hash 锁外）≠ slow_eq_*（Eq 锁内）≠ big_value_*（V::clone
//   锁内）。持久池臂（protocol 4）与每迭代 spawn 臂分离，spawn 成本单列。

/// 便宜 Hash、昂贵 Eq 的探针键：Eq 做 512 轮乘加混合（~µs 级）。
#[derive(Clone, Debug)]
struct SlowEqKey(u64);

impl std::hash::Hash for SlowEqKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        black_box(self.0).hash(state);
    }
}

impl PartialEq for SlowEqKey {
    fn eq(&self, other: &Self) -> bool {
        let mut x = black_box(self.0) ^ black_box(other.0);
        for i in 0..512u64 {
            x = x.wrapping_mul(0x100_0000_01b3).wrapping_add(i);
        }
        x == 0
    }
}

impl Eq for SlowEqKey {}

/// 持久池完成闸：4 任务各自跑完后撞 barrier，主线程同撞 ⇒ 全部完成才返回。
/// 任务体闭包 `Fn + 'static`（Arc 分发进各 worker），不串行化——并发面由
/// 4 个池 worker 真实承担。
fn pool_run_4_tasks<F>(pool: &ThreadPool, tasks: F)
where
    F: Fn(usize) + Send + Sync + 'static,
{
    let barrier = Arc::new(Barrier::new(5));
    let tasks = Arc::new(tasks);
    for t in 0..4 {
        let barrier = Arc::clone(&barrier);
        let tasks = Arc::clone(&tasks);
        pool.execute(move || {
            tasks(t);
            barrier.wait();
        })
        .expect("pool task queued");
    }
    barrier.wait();
}

/// 计时区段外的池收尾守卫：drop 时放行闸任务并 shutdown+join（不悬 worker）。
struct PoolGuard(ThreadPool, Arc<AtomicBool>);

impl Drop for PoolGuard {
    fn drop(&mut self) {
        self.1.store(true, Ordering::Release);
        self.0.shutdown();
        self.0.join();
    }
}

fn cache_contention_persistent(c: &mut Criterion) {
    let mut group = c.benchmark_group("cache_contention_persistent");
    group.sample_size(20);
    group.warm_up_time(Duration::from_millis(400));
    group.measurement_time(Duration::from_secs(1));

    let pool = Arc::new(ThreadPool::new(ThreadPoolTuning::new(4, 4, 64)));

    // ① 持久池竞争（对照既有 expensive_key_get_t4 的每迭代 spawn 形态）：
    //    慢 Hash 键（Hash 锁外）× 4 池 worker × 各 256 次 get。
    let slow: Arc<SyncLruCache<SlowHashKey, u64>> = Arc::new(SyncLruCache::new(1024));
    for k in 0..1024u64 {
        slow.insert(SlowHashKey(k), k);
    }
    group.throughput(Throughput::Elements(1024));
    group.bench_function("persistent_pool_slow_hash_get_t4", |b| {
        let pool = Arc::clone(&pool);
        let slow = Arc::clone(&slow);
        b.iter(move || {
            let slow = Arc::clone(&slow);
            pool_run_4_tasks(&pool, move |t| {
                for i in 0..256u64 {
                    let k = SlowHashKey(black_box(t as u64 + i));
                    black_box(slow.get(&k));
                }
            });
        })
    });

    // ② 慢 Eq 锁内臂（D-251-1 边界）：Eq 在锁内 ⇒ t4 串行化塌缩预期。
    let sloweq: Arc<SyncLruCache<SlowEqKey, u64>> = Arc::new(SyncLruCache::new(1024));
    for k in 0..1024u64 {
        sloweq.insert(SlowEqKey(k), k);
    }
    group.throughput(Throughput::Elements(1));
    group.bench_function("slow_eq_get_t1", |b| {
        b.iter(|| {
            let k = SlowEqKey(black_box(7));
            black_box(sloweq.get(&k));
        })
    });
    group.throughput(Throughput::Elements(1024));
    group.bench_function("persistent_pool_slow_eq_get_t4", |b| {
        let pool = Arc::clone(&pool);
        let sloweq = Arc::clone(&sloweq);
        b.iter(move || {
            let sloweq = Arc::clone(&sloweq);
            pool_run_4_tasks(&pool, move |t| {
                for i in 0..256u64 {
                    let k = SlowEqKey(black_box(t as u64 + i));
                    black_box(sloweq.get(&k));
                }
            });
        })
    });

    // ③ 大值克隆锁内臂：V = 4 KiB 数组，get 的 Option<V> 克隆在锁内。
    let big: Arc<SyncLruCache<u64, [u64; 512]>> = Arc::new(SyncLruCache::new(1024));
    for k in 0..1024u64 {
        big.insert(k, [k; 512]);
    }
    group.throughput(Throughput::Elements(1));
    group.bench_function("big_value_clone_get_t1", |b| {
        b.iter(|| {
            let k = black_box(7u64);
            black_box(big.get(&k));
        })
    });
    group.throughput(Throughput::Elements(1024));
    group.bench_function("persistent_pool_big_value_get_t4", |b| {
        let pool = Arc::clone(&pool);
        let big = Arc::clone(&big);
        b.iter(move || {
            let big = Arc::clone(&big);
            pool_run_4_tasks(&pool, move |t| {
                for i in 0..256u64 {
                    let k = black_box(t as u64 * 256 + i);
                    black_box(big.get(&k));
                }
            });
        })
    });

    // ④ 线程创建成本对照锚（同 4 worker 形态、空闭包）：与①③持久池臂相减
    //    可得池调度摊销上界；与本文件 thread_spawn_join_cost 臂互为印证。
    group.throughput(Throughput::Elements(4));
    group.bench_function("spawn_4_noop_cost", |b| {
        b.iter(|| {
            thread::scope(|s| {
                for _ in 0..4 {
                    s.spawn(|| {});
                }
            })
        })
    });

    pool.shutdown();
    pool.join();
    group.finish();
}

// ---- pools：池宇宙梯度 / 突发 / resize×in-flight / prune 回收 --------------

fn pool_depth_matrix(c: &mut Criterion) {
    let mut group = c.benchmark_group("pool_depth_matrix");
    group.sample_size(20);
    group.warm_up_time(Duration::from_millis(400));
    group.measurement_time(Duration::from_secs(1));

    // ①② 池宇宙梯度 × 8 线程：max16（每片配额极小 ⇒ 亲和片耗尽，强制跨片
    //     miss 扫描）vs max1024（亲和命中主导）。
    let small = Arc::new(ObjectPool::new(16, 8, || Vec::<u8>::with_capacity(256)));
    let large = Arc::new(ObjectPool::new(1024, 512, || Vec::<u8>::with_capacity(256)));
    group.throughput(Throughput::Elements(4096));
    group.bench_function("round_trip_max16_t8", |b| {
        b.iter(|| {
            thread::scope(|s| {
                for _ in 0..8 {
                    let pool = Arc::clone(&small);
                    s.spawn(move || {
                        for _ in 0..512 {
                            let buf = pool.acquire();
                            black_box(&*buf);
                            drop(buf);
                        }
                    });
                }
            })
        })
    });
    group.bench_function("round_trip_max1024_t8", |b| {
        b.iter(|| {
            thread::scope(|s| {
                for _ in 0..8 {
                    let pool = Arc::clone(&large);
                    s.spawn(move || {
                        for _ in 0..512 {
                            let buf = pool.acquire();
                            black_box(&*buf);
                            drop(buf);
                        }
                    });
                }
            })
        })
    });

    // ③ 突发负载：单线程一次借出 64 件全持，再整批归还（突发形状 vs 单件
    //    往返的既有臂）。
    let burst = ObjectPool::new(128, 64, || Vec::<u8>::with_capacity(256));
    group.throughput(Throughput::Elements(64));
    group.bench_function("burst_acquire_64_t1", |b| {
        b.iter(|| {
            let held: Vec<_> = (0..64).map(|_| burst.acquire()).collect();
            black_box(&held.len());
            drop(held);
        })
    });

    // ④ 长持有生命周期：3 件常驻在借（宇宙占用接近 idle 顶）时的第 4 件
    //    往返——长生命周期借出对热路径的挤占。
    let lifetime = ObjectPool::new(8, 4, || Vec::<u8>::with_capacity(256));
    let long_holds: Vec<_> = (0..3).map(|_| lifetime.acquire()).collect();
    black_box(long_holds.len());
    group.throughput(Throughput::Elements(1));
    group.bench_function("round_trip_near_full_t1", |b| {
        b.iter(|| {
            let buf = lifetime.acquire();
            black_box(&*buf);
            drop(buf);
        })
    });
    drop(long_holds);

    // ⑤ resize×in-flight：16 件在借时扩池（配额重分配 vs 在借占用的核对
    //    成本；计时 = resize 调用本身）。
    group.bench_function("resize_inflight_16", |b| {
        b.iter_batched(
            || {
                let pool = Arc::new(ObjectPool::new(64, 32, || Vec::<u8>::with_capacity(256)));
                // 在借件用 owned 形态（句柄自带池引用，可随元组整体搬移）。
                let inflight: Vec<_> = (0..16).map(|_| pool.acquire_owned()).collect();
                (pool, inflight)
            },
            |(pool, inflight)| {
                pool.resize(ObjectPoolTuning {
                    max: 128,
                    idle_cap: 64,
                })
                .expect("resize ok");
                (pool, inflight)
            },
            BatchSize::PerIteration,
        )
    });

    // ⑥ prune 回收：64 件 idle 全量过期回收（计时 = prune_idle 调用）。
    //    先批量借出再整批归还（借还交替会让 idle 恒只 1 件——复用即取走，
    //    装置闸钉住回收数）；ZERO = 契约特判「释放全部 idle」。
    group.throughput(Throughput::Elements(64));
    group.bench_function("prune_idle_64", |b| {
        b.iter_batched(
            || {
                let pool = ObjectPool::new(128, 128, || Vec::<u8>::with_capacity(256));
                let held: Vec<_> = (0..64).map(|_| pool.acquire()).collect();
                drop(held);
                assert_eq!(pool.metrics().pruned, 0);
                pool
            },
            |pool| {
                let pruned =
                    pool.prune_idle_with_clock(Duration::ZERO, &skeleton::clock::SystemClock);
                assert_eq!(pruned, 64, "全量过期必须回收（装置闸）");
                pool
            },
            BatchSize::PerIteration,
        )
    });

    group.finish();
}

// ---- scheduler：墓碑密度 / deadline 分布 / 空转 tick（infra worker 面）----

fn scheduler_depth(c: &mut Criterion) {
    let mut group = c.benchmark_group("scheduler_depth");
    group.sample_size(10);
    group.warm_up_time(Duration::from_millis(500));
    group.measurement_time(Duration::from_secs(2));
    group.throughput(Throughput::Elements(1000));

    // ①② 墓碑密度：1k 远期注册 ×10%/75% 取消后 tick——低密度不触发压实
    //    （tick 带墓碑残留成本），高密度触发全量压实（重建成本入 tick）。
    for (name, density) in [
        ("cancel_density_10_1k", 100usize),
        ("cancel_density_75_1k", 750),
    ] {
        group.bench_function(name, |b| {
            b.iter_batched(
                || Scheduler::new(Arc::new(skeleton::clock::MockClock::new())),
                |sched| {
                    let mut handles = Vec::with_capacity(1000);
                    for _ in 0..1000 {
                        handles.push(
                            sched
                                .try_after(Duration::from_secs(3600), || {})
                                .expect("未关闸注册必成"),
                        );
                    }
                    for h in &handles[..density] {
                        assert!(h.cancel(), "首次取消必成");
                    }
                    drop(handles);
                    let fired = sched.tick();
                    assert_eq!(fired, 0, "远期 deadline ⇒ 零点火");
                    sched
                },
                BatchSize::PerIteration,
            )
        });
    }

    // ③ deadline 对齐：1k 任务同一到期时刻 → 单次 tick 全量点火（堆同层
    //    批量弹出形态；对照既有 fire_burst_1k 的逐条 ZERO 形态）。MockClock
    //    由本线程持 Arc 推进（advance 在计时区段外不成立——本臂含推进）。
    group.bench_function("deadline_aligned_1k", |b| {
        b.iter_batched(
            || {
                let clock = Arc::new(skeleton::clock::MockClock::new());
                let sched = Scheduler::new(Arc::clone(&clock) as Arc<dyn skeleton::clock::Clock>);
                (sched, clock)
            },
            |(sched, clock)| {
                for _ in 0..1000 {
                    sched
                        .try_after(Duration::from_secs(10), || {})
                        .expect("未关闸注册必成")
                        .detach();
                }
                assert!(sched.next_deadline().is_some());
                clock.advance(Duration::from_secs(10));
                let fired = sched.tick();
                assert_eq!(fired, 1000, "同刻任务全量点火");
                (sched, clock)
            },
            BatchSize::PerIteration,
        )
    });

    // ④ deadline 分布：1k 任务 0..1000ms 均布，clock 推进到中点 → tick 只
    //    点火到期的一半（deadline 分布影响点火批大小的形态）。
    group.bench_function("deadline_spread_1k_half_fire", |b| {
        b.iter_batched(
            || {
                let clock = Arc::new(skeleton::clock::MockClock::new());
                let sched = Scheduler::new(Arc::clone(&clock) as Arc<dyn skeleton::clock::Clock>);
                (sched, clock)
            },
            |(sched, clock)| {
                for i in 0..1000u32 {
                    sched
                        .try_after(Duration::from_millis(i as u64), || {})
                        .expect("未关闸注册必成")
                        .detach();
                }
                clock.advance(Duration::from_millis(500));
                let fired = sched.tick();
                assert_eq!(
                    fired, 501,
                    "中点及之前任务点火（0..=500ms 共 501 条）、其余留存"
                );
                (sched, clock)
            },
            BatchSize::PerIteration,
        )
    });

    // ⑤ 空转 tick：空调度器上的 tick（idle 唤醒/空转检查成本基线）。
    let idle_sched = Scheduler::new(Arc::new(skeleton::clock::MockClock::new()));
    group.bench_function("idle_tick_empty", |b| {
        b.iter(|| {
            assert_eq!(idle_sched.tick(), 0);
        })
    });

    group.finish();
}

// ---- G01 契约/实现分层锚（issue#266 批次 1；总账 §3-G01-1）----
//
// 总账口径补钉：G01 的 Perf 证据主体在 **infra 层**（SyncStore 执行 skeleton
// 契约），纯契约观察层此前只有 effect_compose_matrix 的 reduce_only 面。本组
// 把「纯契约 beat」与「infra 执行 beat」同 run 相邻计时，臂名内嵌层边界：
// `contract/*` = 裸 `Reducer::reduce` + 空 EffectBuf（无 store/队列/转发/解释器，
// 输入/输出双 black_box 防折叠）；`infra/*` = 同形动作（零效果 reducer）过
// `SyncStore::dispatch` 端到端。两臂之差 = 框架执行层的每拍成本（含
// CountingAllocator 计量噪声，与本 bench 其余臂同口径）。
fn g01_layer_boundary(c: &mut Criterion) {
    let mut group = c.benchmark_group("g01_layer_boundary");
    group
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(2))
        .sample_size(50);

    // 契约层锚：零效果 reducer（Hit）裸 reduce；预热一次兼作鉴别力闸（状态必须
    // 真的推进，防折叠成空操作）。
    let hit = Hit;
    let mut out = EffectBuf::<u64, Beep>::new();
    let mut state = 0u64;
    state = Reducer::reduce(&hit, &state, 0u64, &mut EffectWriter::from(&mut out));
    assert_eq!(state, 1, "契约层锚必须真的推进状态");
    group.bench_function("contract/reduce_only_beat", |b| {
        b.iter(|| {
            state = Reducer::reduce(
                &hit,
                black_box(&state),
                black_box(0u64),
                &mut EffectWriter::from(&mut out),
            );
            black_box(&state);
        })
    });

    // infra 层：同形动作（零效果）过 SyncStore::dispatch 端到端。
    let store = SyncStore::new(Hit, NullFx);
    for _ in 0..1000 {
        store.dispatch(0u64);
    }
    group.bench_function("infra/dispatch_beat", |b| {
        b.iter(|| store.dispatch(black_box(0u64)))
    });

    // G01 EffectBuf 梯度（#276 P0-A）：产 k 条效果/拍的 contract reduce 与
    // infra dispatch 同形对照（k = small 4 / large 64，锚定 effect_batch_forward
    // 既有档位；reducer 复用 BatchProducer，两层数字同形）。契约臂每拍 clear
    // 复用 EffectBuf（排空计入臂内，与 infra 转发环排空同形）；预热拍断言
    // 缓冲恰 k 条，兼作鉴别力闸（防折叠成空操作）。
    for (label, per_action) in [("small", 4u64), ("large", 64u64)] {
        let producer = BatchProducer { per_action };
        let mut out = EffectBuf::<u64, Beep>::new();
        let mut state = 0u64;
        state = Reducer::reduce(&producer, &state, 0u64, &mut EffectWriter::from(&mut out));
        assert_eq!(
            out.len(),
            per_action as usize,
            "契约层梯度臂必须真的产 {label} 档效果"
        );
        group.bench_function(format!("contract/{label}"), |b| {
            b.iter(|| {
                state = Reducer::reduce(
                    &producer,
                    black_box(&state),
                    black_box(0u64),
                    &mut EffectWriter::from(&mut out),
                );
                black_box(&state);
                out.clear();
            })
        });

        // infra 同形对照：同 k reducer 过 SyncStore::dispatch 端到端（效果由
        // 转发环排空、NullFx 吞掉）；预热到稳态容量。
        let store = SyncStore::new(BatchProducer { per_action }, NullFx);
        for _ in 0..10 {
            store.dispatch(1u64);
        }
        group.bench_function(format!("infra/{label}"), |b| {
            b.iter(|| store.dispatch(black_box(1u64)))
        });
    }
    group.finish();
}

// ---- G52 原地组合器（compose_mut）深度/宽度梯度（issue#266 批次 1）----
//
// G52「原地路径零臂」补账：同一矩阵夹具（compose_matrix_fixture）只取 `Path::Mut`
// 单态化（`with_root_mut!`，叶子 = `BufferedMut`、层 = `MutNode`、根 = `MutRoot`
// 走 `transactional_reduce`），(d,w) ∈ {1,2,4}×{4,16} 梯度，o/f/s 钉基线
// （d2w4o16f1s8）。两观察层同矩阵口径：`reduce_only` = 纯事务根 reduce（每拍唯一
// 一次根快照 + 原地下推），`dispatch` = SyncStore 端到端稳态。baseline 档
// （d2_w4）追加 fused/compat 相邻臂作同 run 漂移锚（与 G51 矩阵读数的可比性由
// 同 run 相邻计时保证，不改写既有组的原始统计）。
// **panic 路径不计入本组稳态**：原地事务的 panic/无部分提交语义在测试面
// （tests/compose_mut.rs ②）钉死；展开成本若混进稳态梯度会污染样本统计，
// 独立成组见 `compose_mut_panic_path`。
fn compose_mut_gradient(c: &mut Criterion) {
    use compose_matrix_fixture::*;

    /// 梯度臂解释器：只吞效果（夹具 `Run` 无副作用）。
    struct MutGradFx;

    impl skeleton::EffectRuntime<Act, Op> for MutGradFx {
        fn run(&mut self, _effect: Effect<Act, Op>, _back: &skeleton::ActionSender<Act>) {}
    }

    let mut group = c.benchmark_group("compose_mut_gradient");
    group
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(2))
        .sample_size(50);
    for (tag, cfg) in [
        (
            "d1_w4",
            Config {
                d: 1,
                ..Config::BASELINE
            },
        ),
        ("d2_w4", Config::BASELINE),
        (
            "d4_w4",
            Config {
                d: 4,
                ..Config::BASELINE
            },
        ),
        (
            "d1_w16",
            Config {
                d: 1,
                w: 16,
                ..Config::BASELINE
            },
        ),
        (
            "d2_w16",
            Config {
                w: 16,
                ..Config::BASELINE
            },
        ),
        (
            "d4_w16",
            Config {
                d: 4,
                w: 16,
                ..Config::BASELINE
            },
        ),
    ] {
        assert!(cfg.fits(), "梯度配置超深尺寸硬界: {tag}");
        group.throughput(Throughput::Elements(cfg.o as u64));
        with_root_mut!(cfg, |root, initial| {
            let act = Act::leaf(cfg, Target::First);
            let mut out = EffectBuf::<Act, Op>::new();
            let mut state = initial;
            for _ in 0..100 {
                state = Reducer::reduce(&root, &state, act, &mut EffectWriter::from(&mut out));
                out.clear();
            }
            group.bench_function(format!("mut/reduce_only/{tag}"), |b| {
                b.iter(|| {
                    state = Reducer::reduce(
                        &root,
                        black_box(&state),
                        black_box(act),
                        &mut EffectWriter::from(&mut out),
                    );
                    out.clear();
                    black_box(&state);
                })
            });
        });
        with_root_mut!(cfg, |root, _initial| {
            let act = Act::leaf(cfg, Target::First);
            let store = SyncStore::new(root, MutGradFx);
            for _ in 0..1000 {
                store.dispatch(act);
            }
            group.bench_function(format!("mut/dispatch/{tag}"), |b| {
                b.iter(|| store.dispatch(black_box(act)))
            });
            store.close();
        });
    }
    // baseline 档漂移锚：旧路径（fused/compat）同 run 相邻计时。
    for (path, name) in [(Path::Fused, "fused"), (Path::Compat, "compat")] {
        with_root!(Config::BASELINE, path, Target::First, |root, _initial| {
            let act = Act::leaf(Config::BASELINE, Target::First);
            let store = SyncStore::new(root, MutGradFx);
            for _ in 0..1000 {
                store.dispatch(act);
            }
            group.bench_function(format!("{name}/dispatch/d2_w4"), |b| {
                b.iter(|| store.dispatch(black_box(act)))
            });
            store.close();
        });
    }
    group.finish();
}

// ---- G52 附属：原地事务 panic 路径（issue#266 批次 1）----
//
// **非稳态组**——panic 展开成本刻意不进 compose_mut_gradient 的稳态样本。本组
// 量「panic_any（空载荷、no-op hook，无消息格式化噪声）+ catch_unwind + 事务根
// 展开」的底价，读数不可与稳态梯度臂比较。无部分提交语义本体在
// tests/compose_mut.rs ② 钉死（工作副本随展开丢弃、已提交状态不动）。
#[derive(Debug)]
struct PanicProbe;

/// panic 注入 FragmentMut：进 reduce_mut 即 panic_any（无消息格式化）。
struct BoomMut;

impl FragmentMut for BoomMut {
    type State = u64;
    type Action = u64;
    type Op = Beep;

    fn reduce_mut<S>(&self, _state: &mut u64, _action: u64, _out: &mut S)
    where
        S: skeleton::EffectSink<Effect<u64, Beep>>,
    {
        std::panic::panic_any(PanicProbe);
    }
}

fn compose_mut_panic_path(c: &mut Criterion) {
    let mut group = c.benchmark_group("compose_mut_panic_path");
    group.throughput(Throughput::Elements(1));
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let frag = BoomMut;
    let committed = 7u64;
    let mut out = EffectBuf::<u64, Beep>::new();
    group.bench_function("catch_unwind/transactional_root", |b| {
        b.iter(|| {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                transactional_reduce(&frag, black_box(&committed), black_box(0u64), &mut out)
            }));
            assert!(r.is_err(), "panic 路径臂必须真的 panic（鉴别力守卫）");
            let _ = black_box(r);
        })
    });
    std::panic::set_hook(default_hook);
    group.finish();
}

// ---- G03 解释器面：forward 真实负载与 panic 传播（issue#266 批次 1）----
//
// #266 P0 明文两条：①解释器 panic/forward 分支负载臂；②禁把 toy loop 当真实
// 负载。`work_sink/*`：每条效果做确定性 1 KiB×8 pass mix + 原子 sink 写回
// （可观测副作用，O(1) 无队列增长）——对照同形 toy 吞效果面即「真实负载 vs
// toy」差价。`panic/*`：**稳态可测**的 panic 形态——解释器在每拍**最后一条**
// 效果处 panic（被中断的那条至多一次调用、后缀为空 ⇒ 每拍队列归零，不会无界
// 增长）；panic 经 dispatch fail-visible 上浮，bench 内 catch_unwind，毒锁在
// 下一拍首条转发处恢复并计入 runtime_panic_count。k=1 = 每拍纯 panic 传播；
// k=16 = 15 次成功转发 + 1 次 panic 传播。
struct WorkFx {
    payload: Arc<[u8]>,
    sink: Arc<AtomicU64>,
}

impl WorkFx {
    fn mix(&self) -> u64 {
        // 载荷取堆缓冲 + 结果 black_box：防 LLVM 常量折叠（#245 方法论）。
        let bytes: &[u8] = black_box(&self.payload[..]);
        let mut acc = 0x9E37_79B9_7F4A_7C15u64;
        for _ in 0..8 {
            for &byte in bytes {
                acc = acc.rotate_left(7) ^ u64::from(byte).wrapping_add(acc);
            }
        }
        black_box(acc)
    }
}

impl skeleton::EffectRuntime<u64, Beep> for WorkFx {
    fn run(&mut self, _effect: Effect<u64, Beep>, _back: &skeleton::ActionSender<u64>) {
        let acc = self.mix();
        self.sink.store(acc, Ordering::Relaxed);
    }
}

/// 每拍最后一条效果处 panic 的解释器：`seen` 累计调用数，每逢 `every` 条
/// panic（k 每拍恰产 `every` 条 ⇒ 每拍一次 panic 落在拍尾、队列每拍归零）。
struct PanicLastFx {
    every: u64,
    seen: Cell<u64>,
}

impl skeleton::EffectRuntime<u64, Beep> for PanicLastFx {
    fn run(&mut self, _effect: Effect<u64, Beep>, _back: &skeleton::ActionSender<u64>) {
        let n = self.seen.get() + 1;
        self.seen.set(n);
        if n.is_multiple_of(self.every) {
            std::panic::panic_any(PanicProbe);
        }
    }
}

fn effect_interpreter_faces(c: &mut Criterion) {
    let mut group = c.benchmark_group("effect_interpreter_faces");
    group
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(2))
        .sample_size(50);
    let payload: Arc<[u8]> = Arc::from(
        (0..1024u32)
            .map(|i| (i.wrapping_mul(31) % 251) as u8)
            .collect::<Vec<u8>>()
            .into_boxed_slice(),
    );

    for k in [1u64, 16] {
        group.throughput(Throughput::Elements(k));
        let store = SyncStore::new(
            BatchProducer { per_action: k },
            WorkFx {
                payload: Arc::clone(&payload),
                sink: Arc::new(AtomicU64::new(0)),
            },
        );
        for _ in 0..4 {
            store.dispatch(0u64);
        }
        group.bench_function(format!("work_sink/k{k}"), |b| {
            b.iter(|| store.dispatch(black_box(0u64)))
        });
        store.close();
    }

    for (k, arm) in [(1u64, "panic/sole_effect"), (16u64, "panic/last_of_16")] {
        group.throughput(Throughput::Elements(k));
        let store = SyncStore::new(
            BatchProducer { per_action: k },
            PanicLastFx {
                every: k,
                seen: Cell::new(0),
            },
        );
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        // 鉴别力预热：每拍必 panic 且经 dispatch 上浮——毒锁恢复计数必须跟上
        // （恢复滞后一拍：第 n 次 panic 在第 n+1 拍首条转发处恢复计数）。
        let dispatched = 6u64;
        for _ in 0..dispatched {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                store.dispatch(black_box(0u64))
            }));
            assert!(r.is_err(), "panic 臂预热必须每拍真的 panic（k={k}）");
        }
        let count = store.runtime_panic_count();
        assert!(
            count >= dispatched - 2,
            "解释器 panic 毒锁恢复计数未跟上（count={count}）"
        );
        group.bench_function(arm, |b| {
            b.iter(|| {
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    store.dispatch(black_box(0u64))
                }));
                assert!(r.is_err(), "panic 臂每拍必须真的 panic");
                let _ = black_box(r);
            })
        });
        std::panic::set_hook(default_hook);
    }
    group.finish();
}

// ---- G03 fxscope spawn+join 并发 N 梯度（issue#266 批次 1）----
//
// 现有 fxscope_spawn_join 是单臂 toy 载荷（async { 1u8 }）；#266 P0 要求
// in-flight N 梯度（N=1/2/4/16；2026-12-15 #276 P0-A 补 16 档）且禁 toy loop
// 当真实负载：任务体做确定性
// 1 KiB×8 pass mix（同 WorkFx 形态；结果跨任务 XOR 归并 + black_box 防折叠）。
// 每 in-flight 一条 spawn_tracked + join（current_thread 运行时：mix 无 await
// 不让出 ⇒ 任务逐个驱动到完成，N 梯度呈现 spawn/join/记账的边际成本）。
fn fxscope_spawn_gradient(c: &mut Criterion) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("bench runtime");
    let scope = FxScope::new();
    let payload: Arc<[u8]> = Arc::from(
        (0..1024u32)
            .map(|i| (i.wrapping_mul(31) % 251) as u8)
            .collect::<Vec<u8>>()
            .into_boxed_slice(),
    );
    let mut group = c.benchmark_group("fxscope_spawn_gradient");
    group
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(2))
        .sample_size(50);
    for n in [1usize, 2, 4, 16] {
        group.throughput(Throughput::Elements(n as u64));
        group.bench_function(format!("spawn_join_n{n}"), |b| {
            b.iter(|| {
                rt.block_on(async {
                    let mut handles = Vec::with_capacity(n);
                    for _ in 0..n {
                        let payload = Arc::clone(&payload);
                        handles.push(
                            scope
                                .spawn_tracked(async move {
                                    let bytes: &[u8] = black_box(&payload[..]);
                                    let mut acc = 0x9E37_79B9_7F4A_7C15u64;
                                    for _ in 0..8 {
                                        for &byte in bytes {
                                            acc = acc.rotate_left(7)
                                                ^ u64::from(byte).wrapping_add(acc);
                                        }
                                    }
                                    black_box(acc)
                                })
                                .expect("scope open"),
                        );
                    }
                    let mut merged = 0u64;
                    for handle in handles {
                        merged ^= handle.join().await.expect("task ok");
                    }
                    black_box(merged)
                })
            })
        });
    }
    group.finish();
}

/// G34-D5 三资源轴/收割/停机矩阵（issue#310 补臂）：空任务与固定工作任务分开、
/// permit 等待档准入 / pending typed 拒绝 / tracked reap / abort fan-out /
/// shutdown drain 各自单独计量。组内两两配对（empty vs work、reap 满vs空、
/// drain 满vs空），runtime 口径组内一致（current_thread，与既有 fxscope 组同形
/// ⇒ 跨组 fxscope_spawn_join 对照仍同口径）。跑法同 infra 目标
/// `cargo +1.96.0 bench -p udf-skeleton-infra --bench infra`（required-features
/// 已含 tokio）。
fn fxscope_resource_g34(c: &mut Criterion) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("bench runtime");
    // 固定工作任务：1 KiB 伪负载（spawn_gradient 同形，量级够区分执行成本）。
    let payload: Arc<[u8]> = Arc::from(
        (0..1024u32)
            .map(|i| (i.wrapping_mul(31) % 251) as u8)
            .collect::<Vec<u8>>()
            .into_boxed_slice(),
    );

    let mut group = c.benchmark_group("fxscope_resource_g34");
    group
        .warm_up_time(Duration::from_millis(500))
        .measurement_time(Duration::from_secs(1))
        .sample_size(20);

    // ①② 空任务 vs 固定工作任务（spawn+join 全周期；执行成本分离对照）。
    for (name, work) in [("spawn_join_empty", false), ("spawn_join_work", true)] {
        let payload = Arc::clone(&payload);
        group.bench_function(name, |b| {
            b.iter(|| {
                let scope = FxScope::new();
                rt.block_on(async {
                    let payload = Arc::clone(&payload);
                    let handle = if work {
                        scope
                            .spawn_tracked(async move {
                                let bytes: &[u8] = black_box(&payload[..]);
                                let mut acc = 0x9E37_79B9_7F4A_7C15u64;
                                for &byte in bytes {
                                    acc = acc.rotate_left(7) ^ u64::from(byte).wrapping_add(acc);
                                }
                                black_box(acc)
                            })
                            .expect("scope open")
                    } else {
                        scope
                            .spawn_tracked(async { black_box(0u64) })
                            .expect("scope open")
                    };
                    black_box(handle.join().await.expect("task ok"))
                })
            })
        });
    }

    // ③ permit 等待档准入：并发闸占满形态下 try_spawn（许可不可取 ⇒ 落等待档
    //    的准入路径；占位任务先被 poll 到 sleep 点 ⇒ 许可确已持有）。
    group.bench_function("permit_wait_admission", |b| {
        b.iter_batched(
            || {
                let scope = Arc::new(FxScope::new().with_concurrency(1));
                rt.block_on(async {
                    let holder = scope
                        .try_spawn_tracked(async {
                            tokio::time::sleep(Duration::from_secs(60)).await;
                        })
                        .expect("holder admitted");
                    while scope.counts().active != 1 {
                        tokio::task::yield_now().await;
                    }
                    (scope, holder)
                })
            },
            |(scope, _holder)| {
                rt.block_on(async {
                    black_box(
                        scope
                            .try_spawn_tracked(async { black_box(0u8) })
                            .expect("waiter admitted to pending axis"),
                    );
                })
            },
            BatchSize::PerIteration,
        )
    });

    // ④ pending 轴 typed 拒绝：max_pending=1 且等待档已占 ⇒ 准入走
    //    `AdmissionError::PendingFull` 拒绝路径（typed 拒绝成本）。
    group.bench_function("pending_full_rejection", |b| {
        b.iter_batched(
            || {
                let scope = Arc::new(FxScope::new().with_concurrency(1).with_max_pending(1));
                rt.block_on(async {
                    let holder = scope
                        .try_spawn_tracked(async {
                            tokio::time::sleep(Duration::from_secs(60)).await;
                        })
                        .expect("holder admitted");
                    let waiter = scope
                        .try_spawn_tracked(async { black_box(0u8) })
                        .expect("waiter admitted");
                    while scope.counts().waiting != 1 {
                        tokio::task::yield_now().await;
                    }
                    (scope, holder, waiter)
                })
            },
            |(scope, _holder, _waiter)| {
                rt.block_on(async {
                    match scope.try_spawn_tracked(async { black_box(0u8) }) {
                        Err(_) => {}
                        Ok(_) => panic!("expected PendingFull rejection"),
                    }
                })
            },
            BatchSize::PerIteration,
        )
    });

    // ⑤⑥ tracked 收割：64 条已完成未收割条目的 try_reap vs 空集 reap（零分配
    //    形态对照）。
    for (name, fill) in [("tracked_reap_64", true), ("tracked_reap_empty", false)] {
        group.bench_function(name, |b| {
            b.iter_batched(
                || {
                    let scope = Arc::new(FxScope::new());
                    rt.block_on(async {
                        if fill {
                            for _ in 0..64u32 {
                                let h = scope
                                    .try_spawn_tracked(async { black_box(0u8) })
                                    .expect("admitted");
                                drop(h); // 句柄即丢：条目滞留集合（已完成未收割）
                            }
                            while scope.in_flight() != 0 {
                                tokio::task::yield_now().await;
                            }
                        }
                        scope
                    })
                },
                |scope| {
                    black_box(scope.try_reap().len());
                },
                BatchSize::PerIteration,
            )
        });
    }

    // ⑦⑧ shutdown drain：16 个已 poll 到 await 点的在途任务 abort fan-out +
    //    等净 vs 空集 shutdown。
    for (name, fill) in [
        ("shutdown_drain_16_inflight", true),
        ("shutdown_drain_empty", false),
    ] {
        group.bench_function(name, |b| {
            b.iter_batched(
                || {
                    let scope = Arc::new(FxScope::new());
                    rt.block_on(async {
                        for _ in 0..16usize {
                            scope
                                .try_spawn_tracked(async {
                                    tokio::time::sleep(Duration::from_secs(60)).await;
                                })
                                .expect("admitted");
                        }
                        if fill {
                            while scope.counts().active != 16 {
                                tokio::task::yield_now().await;
                            }
                        }
                        scope
                    })
                },
                |scope| {
                    let report = rt.block_on(async { scope.shutdown().await });
                    let _ = black_box(report);
                },
                BatchSize::PerIteration,
            )
        });
    }

    group.finish();
}

criterion_group!(
    benches,
    syncstore_drain_saturation,
    thread_pool_scheduling,
    thread_pool_resize,
    thread_pool_retirement,
    view_malformed_inputs,
    journal_flush_replay_recovery,
    cache_contention_persistent,
    pool_depth_matrix,
    scheduler_depth,
    cache_hit_miss_insert_evict_ttl,
    scheduler_register_cancel_tick,
    scheduler_worker_mode,
    fxscope_spawn_join,
    journal_append_line,
    effect_steady_state,
    effect_batch_forward,
    effect_push_forms,
    effect_compose_forms,
    effect_compose_matrix,
    compose_branch_budget,
    dispatch_per_beat,
    notify_dispatch,
    object_pool_acquire_drop,
    object_pool_shard_skew,
    size_class_acquire_drop,
    memory_pool_acquire_drop,
    thread_pool_reject,
    byte_budget_contention,
    state_layout_update,
    state_layout_update_scope,
    state_layout_retention,
    multi_producer_admission,
    multi_producer_dispatch,
    alloc_atomics,
    view_publish,
    view_notify,
    view_region_scan,
    view_bytes_payload,
    view_cells,
    view_region_reader_resource,
    compose_mut_gradient,
    compose_mut_panic_path,
    effect_interpreter_faces,
    fxscope_spawn_gradient,
    fxscope_resource_g34,
    g01_layer_boundary
);
criterion_main!(benches);
