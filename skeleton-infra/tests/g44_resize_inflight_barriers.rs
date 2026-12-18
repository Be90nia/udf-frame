#![cfg(all(feature = "memgov", feature = "pool", feature = "testing"))]
//! G44 整改补证（issue#320）：resize×in-flight barrier 的验收矩阵缺口腿。
//!
//! 分工：shrink×在途预留 / 工厂 panic 基线回滚 / 缩容弃置 Drop 重入已在
//! `tests/memory_pool.rs`（issue#248 收口）——本文件只补四条缺口腿：
//! ① expand×在途工厂 barrier 终态收敛（created/max/idle/borrowed/in_flight
//!   五读数收敛、已预留席位不撤销、扩容 notify_all 唤醒 park 中的等待者）；
//! ② 工厂 panic payload **原样**传播 + 回滚 notify 使 park 中的等待者凭新配额
//!   新建（回滚唤醒的可判别证据：全程无归还路径参与）；
//! ③ in-flight 预留挡 admission——metrics 快照显示「空闲」时容量裁决仍按槽位
//!   真值（快照不作 admission decision 的反例钉）；
//! ④ 归还溢出丢弃路径的对象 `Drop` 重入公开入口（resize/metrics/acquire）
//!   无自锁——缩容弃置腿在 memory_pool.rs，本条补归还溢出腿（`PoolGuard::drop`
//!   的 `gone` 分支）；
//! ⑤ PoolAudit 回调锁外：Resized 发射点三把内部锁空闲的直接证据（issue#99
//!   `resize_locks_free` 测试面）+ 回调重入 resize/metrics/acquire 无死锁
//!   （触发线程挂死 ⇒ 有界通道红）。
//!
//! 判别力说明：所有跨线程推进都用有界通道（5s HANDOFF），失效以超时红呈现，
//! 禁挂死；唯一的 settle-sleep 沿用既有扩容唤醒测试的手法（让等待者真正入
//! park 后再动边界）。

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak, mpsc};
use std::thread;
use std::time::Duration;

use skeleton::pool::{PoolAuditKind, PoolManaged};
use skeleton_infra::memgov::{MemoryPool, MemoryTuning, PoolAcquireTimeout};

/// 跨线程推进的有界上界：失效必须以此超时变红，不允许挂死。
const HANDOFF: Duration = Duration::from_secs(5);

/// 通道发送端的 RAII 兜底：断言 panic 时放行对端（在途工厂 / 持件 worker），
/// 不把对端留在 recv 上挂死。
struct Release(mpsc::Sender<()>);

impl Drop for Release {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

// ── ① expand × 在途工厂 barrier ─────────────────────────────────────────

/// 扩容不得撤销在途创建预留；`notify_all` 让 park 中的等待者及时凭新 max 新建；
/// 全员归还后五读数收敛（in_flight=0、created==idle+borrowed、边界=新配置）。
#[test]
fn expand_with_factory_in_flight_keeps_reservation_and_converges() {
    let calls = Arc::new(AtomicUsize::new(0));
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = Arc::new(Mutex::new(release_rx));
    let make = {
        let calls = Arc::clone(&calls);
        let release_rx = Arc::clone(&release_rx);
        move || {
            // 第 2 次调用（在途工厂）挂住，等主线程扩容并核对后放行。
            if calls.fetch_add(1, Ordering::SeqCst) == 1 {
                entered_tx.send(()).expect("factory entered signal");
                // 发送端弃置 = 同样放行（断言失败不把工厂留在 recv 上）。
                let _ = release_rx.lock().expect("release rx").recv();
            }
            Vec::<u8>::new()
        }
    };
    let p = Arc::new(MemoryPool::new(2, 2, make));
    let mut first = p.acquire(HANDOFF).expect("first seat");
    first.push(7);

    // 在途工厂：席位先于工厂占好（created=2），in_flight 读数显式化。
    let (delivered_tx, delivered_rx) = mpsc::channel();
    let (hold_tx, hold_rx) = mpsc::channel::<()>();
    let hold_rx = Arc::new(Mutex::new(hold_rx));
    let worker = {
        let p = Arc::clone(&p);
        let hold_rx = Arc::clone(&hold_rx);
        thread::spawn(move || {
            let g = p.acquire(HANDOFF).expect("reserved factory must deliver");
            delivered_tx.send(()).expect("delivered signal");
            // 主线程核对期间持有（不得提前归还污染五读数核对）。
            let _ = hold_rx.lock().expect("hold rx").recv();
            drop(g);
        })
    };
    let release_factory = Release(release_tx);
    let release_hold = Release(hold_tx);
    entered_rx
        .recv_timeout(HANDOFF)
        .expect("worker 必须进入工厂（预留先于工厂）");
    assert_eq!(p.slot_snapshot(), (0, 2), "工厂开始前必须已占第二个席位");
    let m = p.metrics();
    assert_eq!(m.core.borrowed, 1, "创建中预留不得计入 borrowed");
    assert_eq!(m.in_flight, 1, "工厂在途窗口 in_flight 必须显式为 1");

    // 扩容前先派等待者并让它真正入 park（旧 max=2 下 created=2 已满 ⇒ 只能
    // park）；settle-sleep 让等待者先于扩容进入等待。
    let (waiter_tx, waiter_rx) = mpsc::channel();
    let waiter = {
        let p = Arc::clone(&p);
        thread::spawn(move || {
            let g = p.acquire(HANDOFF).expect("expand 必须唤醒等待者");
            waiter_tx.send(()).expect("waiter served signal");
            drop(g); // 就地归还，守卫不出线程
        })
    };
    thread::sleep(Duration::from_millis(100));

    // 扩容 2/2 → 4/4：不撤销在途预留、不触发新建；notify_all 唤醒等待者。
    p.resize(MemoryTuning {
        max: 4,
        idle_cap: 4,
    })
    .expect("legal expand");
    // 扩容后的即时读数断言不写：notify_all 已发，等待者随时可能被调度新建，
    // created/calls 的即时窗口读数竞态不可靠——「在途席位不被撤销」由在途
    // 工厂必然交付（delivered）钉住，「无多余工厂调用」由终态 calls==3 钉住。
    assert_eq!(&*first, &[7], "扩容不得夺取调用方手中的对象");
    waiter_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("扩容必须即时唤醒 park 中的等待者（远早于其 5s 超时）");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        3,
        "被唤醒的等待者必须凭新 max 新建（而非等在途工厂放行）"
    );

    // 放行在途工厂 → 交付；随后全员归还，五读数收敛。
    drop(release_factory);
    delivered_rx
        .recv_timeout(HANDOFF)
        .expect("已预留的工厂必须完成并交付");
    drop(first);
    drop(release_hold);
    worker.join().expect("factory worker");
    waiter.join().expect("waiter");

    let m = p.metrics();
    assert_eq!(p.slot_snapshot(), (3, 3), "终态：三件全部留存、席位收敛");
    assert_eq!(m.core.borrowed, 0, "终态无借出");
    assert_eq!(m.core.idle, 3, "终态闲槽=真实件数");
    assert_eq!(m.core.max, 4, "终态边界=扩容后配置");
    assert_eq!(m.in_flight, 0, "终态工厂在途必须归零");
    assert_eq!(calls.load(Ordering::SeqCst), 3, "全程恰好三次工厂调用");
}

// ── ② 工厂 panic：payload 原样传播 + 回滚唤醒等待者 ──────────────────────

/// 工厂 panic 的 payload 必须原样到达调用方（可 downcast 还原原文）；回滚
/// （席位回吐 + notify_one）必须让此前已 park 的等待者凭新配额新建成功——
/// 全程无归还路径参与，唤醒只能来自回滚分支。
#[test]
fn factory_panic_payload_propagates_verbatim_and_rollback_serves_waiter() {
    let calls = Arc::new(AtomicUsize::new(0));
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = Arc::new(Mutex::new(release_rx));
    let make = {
        let calls = Arc::clone(&calls);
        let release_rx = Arc::clone(&release_rx);
        move || {
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                entered_tx.send(()).expect("factory entered signal");
                let _ = release_rx.lock().expect("release rx").recv();
                panic!("factory boom in-flight");
            }
            Vec::<u8>::new()
        }
    };
    let p = Arc::new(MemoryPool::new(1, 1, make));

    // 发起借出的线程：工厂 panic 经 acquire 原样上抛；线程只带出 payload
    // （借出守卫不出线程——守卫非 'static，成功面与本测无关就地弃置）。
    let worker = {
        let p = Arc::clone(&p);
        thread::spawn(
            move || match catch_unwind(AssertUnwindSafe(|| p.acquire(HANDOFF))) {
                Err(payload) => Err(payload),
                Ok(acq) => {
                    drop(acq);
                    Ok(())
                }
            },
        )
    };
    let release_factory = Release(release_tx);
    entered_rx
        .recv_timeout(HANDOFF)
        .expect("worker 必须进入工厂");
    assert_eq!(p.slot_snapshot(), (0, 1), "工厂开始前必须已占席位");
    assert_eq!(
        p.metrics().core.borrowed,
        0,
        "创建中（未交付）不得计入 borrowed"
    );

    // 等待者先起跑并入 park（created=1 ≥ max=1、无闲槽 ⇒ 必然 park）。
    let (waiter_started_tx, waiter_started_rx) = mpsc::channel::<()>();
    let (waiter_tx, waiter_rx) = mpsc::channel();
    let waiter = {
        let p = Arc::clone(&p);
        thread::spawn(move || {
            waiter_started_tx.send(()).expect("waiter start signal");
            let got = p.acquire(HANDOFF).is_ok();
            waiter_tx.send(got).expect("waiter result");
        })
    };
    waiter_started_rx
        .recv_timeout(HANDOFF)
        .expect("waiter 必须先发起 acquire");
    thread::sleep(Duration::from_millis(100));

    // 放行 → 工厂 panic → 回滚（created 1→0 + notify_one）。
    drop(release_factory);
    let caught = worker
        .join()
        .expect("worker 不应自行崩溃（panic 已被 catch_unwind 捕获）");
    let payload = caught.expect_err("工厂 panic 必须原样传播为 unwind payload");
    assert_eq!(
        payload.downcast_ref::<&'static str>(),
        Some(&"factory boom in-flight"),
        "payload 必须原样（逐字、原类型）传播"
    );
    // 回滚后的即时 (created==0) 快照断言不写：notify_one 已发，等待者随时可能
    // 被调度占席新建，窗口读数竞态不可靠——「席位回吐」由下一条钉住：等待者
    // 凭回吐的席位新建成功（若 panic 不回滚 created 停在 1，等待者只能等满
    // 自身 5s 期限后送达假）。
    assert!(
        waiter_rx
            .recv_timeout(HANDOFF + Duration::from_secs(2))
            .expect("等待者必须在期限内有结论（回滚 notify 唤醒⇒真；等满自身期限⇒假但必须送达）"),
        "回滚必须唤醒 park 中的等待者并使其凭新配额新建成功"
    );
    waiter.join().expect("waiter");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "等待者必须是新建（第 2 次工厂调用），不得凭空得件"
    );
    let m = p.metrics();
    assert_eq!(
        p.slot_snapshot(),
        (1, 1),
        "终态：等待者归还件留存、席位收敛"
    );
    assert_eq!(m.core.borrowed, 0);
    assert_eq!(m.in_flight, 0, "终态无工厂在途");
}

// ── ③ metrics 快照不作 admission 决策 ───────────────────────────────────

/// 在途预留窗口里 metrics 快照显示「零占用」（borrowed=0、idle=0）——若容量
/// 裁决按快照走就会误准；真实裁决按槽位锁内 `created` 真值：必须超时且不进
/// 工厂（预留已占满 max）。
#[test]
fn in_flight_reservation_governs_admission_not_metrics_snapshot() {
    let calls = Arc::new(AtomicUsize::new(0));
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = Arc::new(Mutex::new(release_rx));
    let make = {
        let calls = Arc::clone(&calls);
        let release_rx = Arc::clone(&release_rx);
        move || {
            // 第 1 次调用即挂住：在途工厂窗口里快照才显示「零占用」（本测的
            // 前提态）；全程只有这一件在途，无第 2 次调用。
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                entered_tx.send(()).expect("factory entered signal");
                let _ = release_rx.lock().expect("release rx").recv();
            }
            Vec::<u8>::new()
        }
    };
    let p = Arc::new(MemoryPool::new(1, 1, make));

    let worker = {
        let p = Arc::clone(&p);
        thread::spawn(move || {
            let g = p.acquire(HANDOFF).expect("reserved factory must deliver");
            drop(g); // 就地归还 → 终态 idle=1
        })
    };
    let release_factory = Release(release_tx);
    entered_rx
        .recv_timeout(HANDOFF)
        .expect("worker 必须进入工厂");

    // 快照面「看似有空位」：borrowed=0、idle=0、max=1。
    let m = p.metrics();
    assert_eq!(m.core.borrowed, 0);
    assert_eq!(m.core.idle, 0);
    assert_eq!(m.in_flight, 1, "快照必须把占用显式化为 in_flight");
    assert_eq!(p.slot_snapshot(), (0, 1), "槽位真值：席位已被预留占满");

    // admission 按槽位真值（created=1 ≥ max=1）⇒ 必须超时；快照裁决则会误准。
    let blocked = p.acquire(Duration::from_millis(200));
    assert_eq!(
        blocked.err(),
        Some(PoolAcquireTimeout),
        "在途预留必须挡 admission——不得按 metrics 快照误准"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1, "超时路径不得进工厂");

    drop(release_factory);
    worker.join().expect("factory worker");
    let m = p.metrics();
    assert_eq!(m.in_flight, 0, "交付并归还后工厂在途归零");
    assert_eq!(p.slot_snapshot(), (1, 1), "终态：归还件留存");
}

// ── ④ 归还溢出丢弃路径的 Drop 重入公开入口 ───────────────────────────────

/// 归还溢出丢弃的对象：`Drop` 里重入同一池的公开入口（resize/metrics/acquire）。
/// 若溢出对象在 core 临界区内被析构（回归形态：`drop(gone)` 移进
/// `note_return_with` 闭包），重入会在同线程自等非重入锁——以有界通道记红。
struct OverflowProbe {
    pool: OnceLock<Weak<ReentrantPool>>,
    armed: AtomicBool,
    completed: AtomicUsize,
}

impl OverflowProbe {
    fn probe(&self) {
        if !self.armed.load(Ordering::SeqCst) {
            return;
        }
        let pool = self
            .pool
            .get()
            .and_then(Weak::upgrade)
            .expect("probe pool alive");
        // 三个公开入口全部重入：任何内部锁仍被归还路径持有 ⇒ 同线程自锁。
        pool.resize(MemoryTuning {
            max: 2,
            idle_cap: 1,
        })
        .expect("溢出 Drop 内重入 resize 必须无自锁");
        let m = pool.metrics();
        assert_eq!(
            (m.core.max, m.idle_cap),
            (2, 1),
            "重入读数必须看到已提交配置"
        );
        let g = pool
            .acquire(Duration::ZERO)
            .expect("重入 acquire 必须看到已提交的闲槽");
        assert_eq!(g.0, 1, "重入借到的必须是刚提交的留存件（首个工厂件）");
        drop(g); // 就地归还（留存判据内），不再触发探针
        self.completed.fetch_add(1, Ordering::SeqCst);
    }
}

/// 池件：序号（判别「哪一件」——探针件无内容可比较）+ 探针弱引用（断环）；
/// `Drop` 即重入探针。
struct ReentrantItem(usize, Weak<OverflowProbe>);

impl Drop for ReentrantItem {
    fn drop(&mut self) {
        if let Some(probe) = self.1.upgrade() {
            probe.probe();
        }
    }
}

type ReentrantPool = MemoryPool<ReentrantItem, Box<dyn Fn() -> ReentrantItem + Send + Sync>>;

#[test]
fn return_overflow_drop_reenters_public_api_without_self_lock() {
    let probe = Arc::new(OverflowProbe {
        pool: OnceLock::new(),
        armed: AtomicBool::new(false),
        completed: AtomicUsize::new(0),
    });
    let weak_probe = Arc::downgrade(&probe);
    let next_id = Arc::new(AtomicUsize::new(0));
    let p: Arc<ReentrantPool> = {
        let handle = weak_probe.clone();
        let next_id = Arc::clone(&next_id);
        Arc::new(MemoryPool::new(
            2,
            2,
            Box::new(move || {
                ReentrantItem(next_id.fetch_add(1, Ordering::SeqCst) + 1, handle.clone())
            }) as Box<dyn Fn() -> ReentrantItem + Send + Sync>,
        ))
    };
    assert!(
        probe.pool.set(Arc::downgrade(&p)).is_ok(),
        "probe 只接线一次"
    );

    // 归还+溢出全程放 worker：回归形态（析构进锁内）= 同线程自锁，以有界
    // 通道记红而非挂死。
    let (done_tx, done_rx) = mpsc::channel();
    let worker_probe = Arc::clone(&probe);
    let worker = {
        let p = Arc::clone(&p);
        thread::spawn(move || {
            let a = p.acquire(Duration::ZERO).expect("slot a");
            let b = p.acquire(Duration::ZERO).expect("slot b");
            assert_eq!(a.0, 1, "第一件来自第一次工厂调用");
            assert_eq!(b.0, 2, "第二件来自第二次工厂调用");
            p.resize(MemoryTuning {
                max: 2,
                idle_cap: 1,
            })
            .expect("legal shrink");
            worker_probe.armed.store(true, Ordering::SeqCst);
            drop(a); // 留存（idle 0<1 且 0+1<2）——对象不析构，探针不触发
            drop(b); // 溢出丢弃（idle 1<1 不成立）⇒ Drop ⇒ 探针重入
            worker_probe.armed.store(false, Ordering::SeqCst);
            done_tx.send(()).expect("done signal");
        })
    };
    done_rx
        .recv_timeout(HANDOFF)
        .expect("溢出丢弃路径析构不得落在内部锁内（重入自锁=红）");
    worker.join().expect("worker");

    assert_eq!(
        probe.completed.load(Ordering::SeqCst),
        1,
        "溢出丢弃恰好一次 ⇒ 探针恰好触发一次"
    );
    let m = p.metrics();
    assert_eq!(
        p.slot_snapshot(),
        (1, 1),
        "终态：留存件（含探针内就地归还）在槽"
    );
    assert_eq!(m.core.borrowed, 0);
    assert_eq!(m.core.dropped_overflow, 1, "溢出计数恰好一次");
}

// ── ⑤ PoolAudit 回调锁外：三锁空闲直接证据 + 重入公开入口 ─────────────────

/// Resized 回调探针状态：位挡递归（回调内重入 resize 也会发 Resized），
/// 锁外直接证据（`resize_locks_free`）与重入三入口成功的落账。
struct AuditProbe {
    pool: OnceLock<Weak<ReentrantPool>>,
    entered: AtomicBool,
    locks_free: AtomicBool,
    reentry_ok: AtomicBool,
}

impl AuditProbe {
    fn on_resized(&self) {
        if self.entered.swap(true, Ordering::SeqCst) {
            return; // 回调内重入 resize 的 Resized 不再进（防无界递归）
        }
        let Some(pool) = self.pool.get().and_then(Weak::upgrade) else {
            return;
        };
        // 直接证据：Resized 在三把内部锁（resizing/inner/core）全部空闲处发射。
        if pool.resize_locks_free() == (true, true, true) {
            self.locks_free.store(true, Ordering::SeqCst);
        }
        // 重入三公开入口：回调若被移进任何内部锁（回归形态），同线程重入自等
        // ⇒ worker 挂死 ⇒ 主线程有界通道 5s 红，不挂死套件。
        let resized = pool
            .resize(MemoryTuning {
                max: 2,
                idle_cap: 1,
            })
            .is_ok();
        let m = pool.metrics();
        let borrowed = pool.acquire(Duration::ZERO).is_ok();
        if resized && (m.core.max, m.idle_cap) == (2, 1) && borrowed {
            self.reentry_ok.store(true, Ordering::SeqCst);
        }
    }
}

/// Resized 回调在全部内部锁之外执行：锁空闲直接证据 + 重入不死锁（回归形态
/// 「回调移进锁内」= 同线程自等 ⇒ 触发线程挂死 ⇒ 有界通道红）。
#[test]
fn audit_callback_runs_outside_all_locks_and_reenters_public_api() {
    let probe = Arc::new(OverflowProbe {
        pool: OnceLock::new(),
        armed: AtomicBool::new(false),
        completed: AtomicUsize::new(0),
    });
    let audit = Arc::new(AuditProbe {
        pool: OnceLock::new(),
        entered: AtomicBool::new(false),
        locks_free: AtomicBool::new(false),
        reentry_ok: AtomicBool::new(false),
    });
    let weak_probe = Arc::downgrade(&probe);
    let next_id = Arc::new(AtomicUsize::new(0));
    let p: Arc<ReentrantPool> = {
        let handle = weak_probe.clone();
        let next_id = Arc::clone(&next_id);
        Arc::new(MemoryPool::new(
            2,
            2,
            Box::new(move || {
                ReentrantItem(next_id.fetch_add(1, Ordering::SeqCst) + 1, handle.clone())
            }) as Box<dyn Fn() -> ReentrantItem + Send + Sync>,
        ))
    };
    assert!(
        probe.pool.set(Arc::downgrade(&p)).is_ok(),
        "probe 只接线一次"
    );
    assert!(
        audit.pool.set(Arc::downgrade(&p)).is_ok(),
        "audit 只接线一次"
    );

    let ticket = {
        let audit = Arc::clone(&audit);
        PoolManaged::subscribe_audit(&*p, move |e| {
            if e.kind == PoolAuditKind::Resized {
                audit.on_resized();
            }
        })
    };

    // 触发放 worker：回归形态 = 回调重入自锁 = worker 挂死 ⇒ 有界通道 5s 红。
    let (done_tx, done_rx) = mpsc::channel();
    let worker = {
        let p = Arc::clone(&p);
        thread::spawn(move || {
            p.resize(MemoryTuning {
                max: 3,
                idle_cap: 3,
            })
            .expect("legal expand");
            done_tx.send(()).expect("done signal");
        })
    };
    done_rx
        .recv_timeout(HANDOFF)
        .expect("Resized 回调必须在锁外执行（回调重入自锁=worker 挂死=此处红）");
    worker.join().expect("worker");

    assert!(
        audit.entered.load(Ordering::SeqCst),
        "Resized 回调必须真的进入"
    );
    assert!(
        audit.locks_free.load(Ordering::SeqCst),
        "回调发射点三把内部锁必须全部空闲（锁外直接证据）"
    );
    assert!(
        audit.reentry_ok.load(Ordering::SeqCst),
        "回调重入 resize/metrics/acquire 必须全部成功且读到已提交配置"
    );

    let m = p.metrics();
    assert_eq!(
        (m.core.max, m.idle_cap),
        (2, 1),
        "回调内重入 resize 的提交为最终态（回调真实执行的重入留痕）"
    );
    drop(ticket);
}
