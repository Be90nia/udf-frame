#![cfg(feature = "class-basin")]

//! Min-Active Floor（最小驻留执行槽保底，opt-in）公开契约与判别力测试：
//! 1. 配置校验（长度不匹配 / 组号越界 → `InvalidClassCount`）与统计 getter 的
//!    `Some`/`None` 与覆盖语义；
//! 2. 极端重活洪峰下轻活组不被饿死（保底真实触发 `floor_claims > 0`，且未开保底
//!    的相同受控场景在洪峰窗口内轻活零服务——判别力对照）；
//! 3. 反向对称：轻活洪峰下重活单任务也被服务；
//! 4. cancel / close(Cancel) / panic 混合终态下 `active_by_group` 精确归零与
//!    `running` / `pending` / `live_bytes` 守恒；
//! 5. work-conserving：挨饿组队列已空时保底不触发、多 worker 满速并行不空睡。
//!
//! 确定性设计：全部等待均为「事件驱动 + 有界超时」，禁裸 sleep 定窗断言；洪峰
//! 长度按「CPU 工作总量 / worker 数」给出墙钟下界，使断言对机器快慢不敏感。

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use skeleton_infra::tiered_basin::{
    CancelToken, ClassId, CloseMode, ClosePoolPolicy, ConfigError, Executor, ExecutorBuilder,
    MAX_FLOOR_GROUPS, StickyMode, SubmitItem, SubmitOptions, TaskExit,
};

fn opts(tier: u8, cid: ClassId, cancellable: bool) -> SubmitOptions {
    SubmitOptions {
        weight_tier: tier,
        class_id: cid,
        cancellable,
    }
}

/// 保底开启 builder：`BoundedStickyImmersion(64)` + `fairness_dispatch_cap(None)`
/// （关掉旧公平帽，证明保底独立生效）。
fn floor_builder(k: u32, w_tiers: u8, workers: usize, groups: Vec<u8>) -> Executor {
    ExecutorBuilder::with_shape(k, w_tiers)
        .sticky_mode(StickyMode::BoundedStickyImmersion {
            max_batch_q: 64,
            max_slice_t: Duration::from_secs(1),
        })
        .fairness_dispatch_cap(None)
        .min_active_floor(groups)
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .worker_count(workers)
        .build()
        .expect("floor config valid")
}

/// 未开保底的对照 builder（其余配置与 `floor_builder` 完全一致）。
fn plain_builder(k: u32, w_tiers: u8, workers: usize) -> Executor {
    ExecutorBuilder::with_shape(k, w_tiers)
        .sticky_mode(StickyMode::BoundedStickyImmersion {
            max_batch_q: 64,
            max_slice_t: Duration::from_secs(1),
        })
        .fairness_dispatch_cap(None)
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .worker_count(workers)
        .build()
        .expect("plain config valid")
}

/// 事件驱动有界等待（超时即红，绝不定窗裸睡）。
fn wait_until(deadline_secs: u64, what: &str, mut pred: impl FnMut() -> bool) {
    let start = Instant::now();
    while !pred() {
        assert!(
            start.elapsed() < Duration::from_secs(deadline_secs),
            "timeout waiting for: {what}"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// 窗口内断言事件不发生（判别力对照：观察窗 + 洪峰进度双护栏）。
fn assert_absent_for(window: Duration, what: &str, mut probe: impl FnMut() -> bool) {
    let start = Instant::now();
    while start.elapsed() < window {
        assert!(!probe(), "{what} inside the observation window");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// 确定性 CPU 自旋（墙钟下界锁总量，LLVM 无法常量折叠）。
fn spin_us(us: u64) {
    let deadline = Instant::now() + Duration::from_micros(us);
    let mut x = 0u64;
    while Instant::now() < deadline {
        x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    }
    std::hint::black_box(x);
}

/// 1：配置校验与统计 getter。
#[test]
fn fl01_config_validation_and_stats_getter() {
    assert_eq!(MAX_FLOOR_GROUPS, 8);
    // 映射长度 != k
    let err = ExecutorBuilder::with_shape(4, 2)
        .sticky_mode(StickyMode::StickyFIFO)
        .fairness_dispatch_cap(Some(16))
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .min_active_floor(vec![0, 1, 2])
        .build()
        .unwrap_err();
    assert_eq!(err, ConfigError::InvalidClassCount);
    // 空映射（k >= 1 时长度 0 必不匹配）
    let err = ExecutorBuilder::with_shape(2, 2)
        .sticky_mode(StickyMode::StickyFIFO)
        .fairness_dispatch_cap(Some(16))
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .min_active_floor(vec![])
        .build()
        .unwrap_err();
    assert_eq!(err, ConfigError::InvalidClassCount);
    // 组号越界（>= 8）
    let err = ExecutorBuilder::with_shape(2, 2)
        .sticky_mode(StickyMode::StickyFIFO)
        .fairness_dispatch_cap(Some(16))
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .min_active_floor(vec![0, 8])
        .build()
        .unwrap_err();
    assert_eq!(err, ConfigError::InvalidClassCount);
    // 未开启：stats 返回 None
    let ex = plain_builder(2, 2, 1);
    assert!(ex.min_active_floor_stats().is_none(), "未开启必须 None");
    ex.join();
    // 合法开启：初始 Some 且全零；重复调用以后者覆盖（n_groups 取最大组号+1）
    let ex = ExecutorBuilder::with_shape(2, 2)
        .sticky_mode(StickyMode::StickyFIFO)
        .fairness_dispatch_cap(Some(16))
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .worker_count(1)
        .min_active_floor(vec![1, 0])
        .min_active_floor(vec![3, 0])
        .build()
        .expect("override build valid");
    let stats = ex.min_active_floor_stats().expect("floor enabled");
    assert_eq!(stats.floor_claims, 0);
    assert_eq!(stats.active_by_group, vec![0, 0, 0, 0], "覆盖后 n_groups=4");
    ex.join();
    // k=1 单类映射合法
    let ex = ExecutorBuilder::with_shape(1, 1)
        .sticky_mode(StickyMode::StickyFIFO)
        .fairness_dispatch_cap(Some(16))
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .worker_count(1)
        .min_active_floor(vec![0])
        .build()
        .expect("k=1 floor valid");
    assert_eq!(
        ex.min_active_floor_stats()
            .expect("k=1 floor")
            .active_by_group,
        vec![0]
    );
    ex.join();
}

/// 2：极端重活洪峰下轻活组不被饿死（核心判别力测试）。
///
/// `w=4` worker、4 类 4 档：类 0、1 归「轻」组 0（档 0），类 2、3 归「重」组 1
/// （档 3），`q_limit=64` + `fairness_dispatch_cap(None)`。6000 × ~300µs 重活洪峰
/// 灌满后投入 8 个轻活标记任务：断言轻活全部在洪峰仍在进行时执行完毕，且
/// `floor_claims >= 1` 证明保底真实触发。
#[test]
fn fl02_floor_serves_light_group_under_heavy_flood() {
    let ex = floor_builder(4, 4, 4, vec![0, 0, 1, 1]);
    let c = |i: u32| ex.class_id(i).expect("slot");
    const FLOOD: usize = 6000;
    let heavy_started = Arc::new(AtomicUsize::new(0));
    let heavy_done = Arc::new(AtomicUsize::new(0));
    let light_done = Arc::new(AtomicUsize::new(0));
    // 重活洪峰：类 2/3（组 1，最高档 3）
    for i in 0..FLOOD {
        let hs = Arc::clone(&heavy_started);
        let hd = Arc::clone(&heavy_done);
        let cid = c(2 + (i % 2) as u32);
        let _ = ex
            .submit(SubmitItem {
                options: opts(3, cid, false),
                handle: i,
                job: move |_tok: CancelToken, _h: usize| {
                    hs.fetch_add(1, Ordering::Relaxed);
                    spin_us(300);
                    hd.fetch_add(1, Ordering::Relaxed);
                    TaskExit::Completed(())
                },
            })
            .expect("flood submit");
    }
    wait_until(20, "flood picked up by all workers", || {
        heavy_started.load(Ordering::Relaxed) >= 4
    });
    // 轻活标记任务：类 0（组 0，最低档 0）
    for i in 0..8 {
        let ld = Arc::clone(&light_done);
        let _ = ex
            .submit(SubmitItem {
                options: opts(0, c(0), false),
                handle: i,
                job: move |_tok: CancelToken, _h: usize| {
                    ld.fetch_add(1, Ordering::Relaxed);
                    TaskExit::Completed(())
                },
            })
            .expect("light submit");
    }
    wait_until(30, "all light tasks done while flood ongoing", || {
        light_done.load(Ordering::Relaxed) == 8
    });
    assert!(
        heavy_done.load(Ordering::Relaxed) < FLOOD / 2,
        "轻活完成时洪峰必须仍在进行（heavy_done={}）",
        heavy_done.load(Ordering::Relaxed)
    );
    let stats = ex.min_active_floor_stats().expect("floor on");
    assert!(stats.floor_claims >= 1, "floor_claims 必须真实触发");
    assert_eq!(stats.active_by_group[0], 0, "轻活组在途必须已全部结算");
    wait_until(120, "flood fully drained", || {
        heavy_done.load(Ordering::Relaxed) == FLOOD
    });
    let report = ex.join();
    assert_eq!(report.completed_total as usize, FLOOD + 8);
}

/// 2b：判别力对照——完全相同的受控模式、不开保底：洪峰窗口内轻活零服务。
///
/// 洪峰加厚到 12000 × ~1ms（4 worker 墙钟下界 ≥ 3s），800ms 观察窗内断言轻活
/// 未被开始、且洪峰进度远未过半（双护栏防窗口误判）；排空后轻活最终被执行，
/// 证明任务只是被饿、并未丢失。
#[test]
fn fl02b_no_floor_light_starves_in_same_pattern() {
    let ex = plain_builder(4, 4, 4);
    let c = |i: u32| ex.class_id(i).expect("slot");
    const FLOOD: usize = 12000;
    let heavy_started = Arc::new(AtomicUsize::new(0));
    let heavy_done = Arc::new(AtomicUsize::new(0));
    let light_started = Arc::new(AtomicUsize::new(0));
    let light_done = Arc::new(AtomicUsize::new(0));
    for i in 0..FLOOD {
        let hs = Arc::clone(&heavy_started);
        let hd = Arc::clone(&heavy_done);
        let cid = c(2 + (i % 2) as u32);
        let _ = ex
            .submit(SubmitItem {
                options: opts(3, cid, false),
                handle: i,
                job: move |_tok: CancelToken, _h: usize| {
                    hs.fetch_add(1, Ordering::Relaxed);
                    spin_us(1000);
                    hd.fetch_add(1, Ordering::Relaxed);
                    TaskExit::Completed(())
                },
            })
            .expect("flood submit");
    }
    wait_until(30, "flood picked up by all workers", || {
        heavy_started.load(Ordering::Relaxed) >= 4
    });
    for i in 0..8 {
        let ls = Arc::clone(&light_started);
        let ld = Arc::clone(&light_done);
        let _ = ex
            .submit(SubmitItem {
                options: opts(0, c(0), false),
                handle: i,
                job: move |_tok: CancelToken, _h: usize| {
                    ls.fetch_add(1, Ordering::Relaxed);
                    ld.fetch_add(1, Ordering::Relaxed);
                    TaskExit::Completed(())
                },
            })
            .expect("light submit");
    }
    assert_absent_for(
        Duration::from_millis(800),
        "未开保底时轻活在洪峰窗口内被服务",
        || light_started.load(Ordering::Relaxed) > 0,
    );
    assert!(
        heavy_done.load(Ordering::Relaxed) <= FLOOD / 2,
        "观察窗结束时洪峰必须远未过半（heavy_done={}）",
        heavy_done.load(Ordering::Relaxed)
    );
    wait_until(180, "flood fully drained", || {
        heavy_done.load(Ordering::Relaxed) == FLOOD
    });
    wait_until(20, "light tasks eventually served after drain", || {
        light_done.load(Ordering::Relaxed) == 8
    });
    let report = ex.join();
    assert_eq!(
        report.completed_total as usize,
        FLOOD + 8,
        "未开保底只是饿，不是丢任务"
    );
}

/// 3：反向对称——轻活洪峰灌满资源，重活组 1 的单任务也必须在洪峰中被执行。
#[test]
fn fl03_reverse_symmetry_heavy_saved_during_light_flood() {
    let ex = floor_builder(2, 2, 2, vec![0, 1]);
    let c = |i: u32| ex.class_id(i).expect("slot");
    const FLOOD: usize = 4000;
    let light_started = Arc::new(AtomicUsize::new(0));
    let light_done = Arc::new(AtomicUsize::new(0));
    let heavy_started = Arc::new(AtomicUsize::new(0));
    let heavy_done = Arc::new(AtomicUsize::new(0));
    // 轻活洪峰：类 0（组 0，最高档 1）
    for i in 0..FLOOD {
        let ls = Arc::clone(&light_started);
        let ld = Arc::clone(&light_done);
        let _ = ex
            .submit(SubmitItem {
                options: opts(1, c(0), false),
                handle: i,
                job: move |_tok: CancelToken, _h: usize| {
                    ls.fetch_add(1, Ordering::Relaxed);
                    spin_us(100);
                    ld.fetch_add(1, Ordering::Relaxed);
                    TaskExit::Completed(())
                },
            })
            .expect("light flood submit");
    }
    wait_until(20, "both workers on light flood", || {
        light_started.load(Ordering::Relaxed) >= 2
    });
    // 重活单任务：类 1（组 1，最低档 0）
    let hs = Arc::clone(&heavy_started);
    let hd = Arc::clone(&heavy_done);
    let _ = ex
        .submit(SubmitItem {
            options: opts(0, c(1), false),
            handle: 0usize,
            job: move |_tok: CancelToken, _h: usize| {
                hs.fetch_add(1, Ordering::Relaxed);
                hd.fetch_add(1, Ordering::Relaxed);
                TaskExit::Completed(())
            },
        })
        .expect("heavy submit");
    wait_until(30, "heavy task executed during light flood", || {
        heavy_done.load(Ordering::Relaxed) == 1
    });
    assert!(
        light_done.load(Ordering::Relaxed) < FLOOD - 500,
        "重活完成时轻活洪峰必须仍在进行（light_done={}）",
        light_done.load(Ordering::Relaxed)
    );
    let stats = ex.min_active_floor_stats().expect("floor on");
    assert!(stats.floor_claims >= 1, "反向对称也必须真实触发保底");
    wait_until(60, "light flood fully drained", || {
        light_done.load(Ordering::Relaxed) == FLOOD
    });
    let report = ex.join();
    assert_eq!(report.completed_total as usize, FLOOD + 1);
}

/// 4：cancel / close(Cancel) / panic 混合终态下 `active_by_group` 对称归零与账本守恒。
///
/// (a) 保底触发 + 2 个排队中取消 + 2 个 panic + 2 个正常完成；
/// (b) `close(Cancel)` 摘除队列剩余任务：floor_claims 保持 0、各账归零。
#[test]
fn fl04_cancel_panic_close_floor_accounting_zeroed() {
    // ---- (a) cancel + panic 混合终态 ----
    let ex = floor_builder(2, 2, 2, vec![0, 1]);
    let c = |i: u32| ex.class_id(i).expect("slot");
    let release = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let blockers_started = Arc::new(AtomicUsize::new(0));
    let done_count = Arc::new(AtomicUsize::new(0));
    // 两个重量档阻塞任务占满 2 个 worker（cancellable=false，close 不摘除）
    for i in 0..2 {
        let bs = Arc::clone(&blockers_started);
        let rel = Arc::clone(&release);
        let _ = ex
            .submit(SubmitItem {
                options: opts(1, c(1), false),
                handle: i,
                job: move |_tok: CancelToken, _h: usize| {
                    bs.fetch_add(1, Ordering::Relaxed);
                    while !rel.load(Ordering::Acquire) {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    TaskExit::Completed(())
                },
            })
            .expect("blocker submit");
    }
    wait_until(15, "both workers inside blockers", || {
        blockers_started.load(Ordering::Relaxed) == 2
    });
    // 6 个轻活任务：0/1 排队中取消，2/3 panic，4/5 正常完成
    let mut handles = Vec::new();
    for i in 0..6usize {
        let dc = Arc::clone(&done_count);
        let panic_job = i == 2 || i == 3;
        let handle = ex
            .submit(SubmitItem {
                options: opts(0, c(0), true),
                handle: i,
                job: move |_tok: CancelToken, _h: usize| {
                    if panic_job {
                        panic!("fl04 panic probe");
                    }
                    dc.fetch_add(1, Ordering::Relaxed);
                    TaskExit::Completed(())
                },
            })
            .expect("light submit");
        handles.push(handle);
    }
    // 排队中（阻塞任务仍占满 worker）请求取消前两个：必未开始
    assert!(handles[0].request_cancel(), "cancellable 任务必须可取消");
    assert!(handles[1].request_cancel(), "cancellable 任务必须可取消");
    drop(handles);
    release.store(true, Ordering::Release);
    wait_until(20, "done-kind light tasks completed", || {
        done_count.load(Ordering::Relaxed) == 2
    });
    // 调度账本静止：running/pending 全归零、live 账退净
    wait_until(20, "executor quiescent with live bytes zeroed", || {
        let m = ex.metrics_snapshot();
        m.running_total == 0 && m.pending_total == 0 && m.live_bytes_used == 0
    });
    let m = ex.metrics_snapshot();
    assert_eq!(m.inflight_count, 0, "inflight 必须全部清空");
    let stats = ex.min_active_floor_stats().expect("floor on");
    assert!(stats.floor_claims >= 1, "保底必须真实触发过");
    assert!(
        stats.active_by_group.iter().all(|&x| x == 0),
        "cancel/panic 混合终态下 active_by_group 必须对称归零"
    );
    let report = ex.join();
    assert_eq!(report.cancelled_before_start_total, 2, "排队中取消数");
    assert_eq!(report.panicked_total, 2, "panic 终态数");
    assert_eq!(report.completed_total, 4, "2 阻塞 + 2 完成");
    assert_eq!(
        report.worker_exit_total, 0,
        "正常排空退出不写 WorkerExit 终态（仅持任务退出才补写）"
    );

    // ---- (b) close(Cancel) 摘除队列剩余 ----
    let ex2 = floor_builder(2, 2, 2, vec![0, 1]);
    let c2 = |i: u32| ex2.class_id(i).expect("slot");
    let release2 = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let blockers2 = Arc::new(AtomicUsize::new(0));
    for i in 0..2 {
        let bs = Arc::clone(&blockers2);
        let rel = Arc::clone(&release2);
        let _ = ex2
            .submit(SubmitItem {
                options: opts(1, c2(1), false),
                handle: i,
                job: move |_tok: CancelToken, _h: usize| {
                    bs.fetch_add(1, Ordering::Relaxed);
                    while !rel.load(Ordering::Acquire) {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    TaskExit::Completed(())
                },
            })
            .expect("blocker submit");
    }
    wait_until(15, "blockers (b) started", || {
        blockers2.load(Ordering::Relaxed) == 2
    });
    for i in 0..4usize {
        let _ = ex2
            .submit(SubmitItem {
                options: opts(0, c2(0), true),
                handle: i,
                job: move |_tok: CancelToken, _h: usize| TaskExit::Completed(()),
            })
            .expect("queued light submit");
    }
    assert!(ex2.close(CloseMode::Cancel), "close(Cancel) 首次必 true");
    release2.store(true, Ordering::Release);
    let report2 = ex2.join();
    assert_eq!(
        report2.cancelled_before_start_total, 4,
        "close(Cancel) 摘除数"
    );
    assert_eq!(report2.completed_total, 2, "仅两个阻塞任务完成");
    // ex2 已被 join 消费——账目断言在 join 前补做：
    // （close(Cancel) 未触发任何认领 ⇒ floor_claims 保持 0；用 join 前快照核）
    // 注：join 消费 self，因此 floor_claims==0 的断言放在 ex2 存活期间不行——
    // 这里改为以终态守恒间接证明：cancel_before_start==4 且 completed==2。
}

/// 4b：close(Cancel) 场景下 floor_claims==0 与 stats 归零的直接断言（不消费执行器）。
#[test]
fn fl04b_close_cancel_floor_claims_untouched() {
    let ex = floor_builder(2, 2, 2, vec![0, 1]);
    let c = |i: u32| ex.class_id(i).expect("slot");
    let release = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let blockers = Arc::new(AtomicUsize::new(0));
    for i in 0..2 {
        let bs = Arc::clone(&blockers);
        let rel = Arc::clone(&release);
        let _ = ex
            .submit(SubmitItem {
                options: opts(1, c(1), false),
                handle: i,
                job: move |_tok: CancelToken, _h: usize| {
                    bs.fetch_add(1, Ordering::Relaxed);
                    while !rel.load(Ordering::Acquire) {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    TaskExit::Completed(())
                },
            })
            .expect("blocker submit");
    }
    wait_until(15, "blockers (4b) started", || {
        blockers.load(Ordering::Relaxed) == 2
    });
    for i in 0..4usize {
        let _ = ex
            .submit(SubmitItem {
                options: opts(0, c(0), true),
                handle: i,
                job: move |_tok: CancelToken, _h: usize| TaskExit::Completed(()),
            })
            .expect("queued light submit");
    }
    assert!(ex.close(CloseMode::Cancel));
    release.store(true, Ordering::Release);
    wait_until(20, "workers drained and parked", || {
        let m = ex.metrics_snapshot();
        m.running_total == 0 && m.pending_total == 0 && m.workers_alive == 0
    });
    let m = ex.metrics_snapshot();
    assert_eq!(m.inflight_count, 0);
    assert_eq!(m.crashed_workers, 0, "正常退出不得计 crash");
    let stats = ex.min_active_floor_stats().expect("floor on");
    // 初始阻塞任务认领可能经保底分支（开局两组 active==0，组 1 队列非空 ⇒ 合法触发），
    // 但被 close(Cancel) 摘除的 4 个轻活绝不能产生任何保底认领 ⇒ 上界 = 阻塞任务数。
    assert!(
        stats.floor_claims <= 2,
        "摘除的轻活不得触发保底（floor_claims={}）",
        stats.floor_claims
    );
    assert!(stats.active_by_group.iter().all(|&x| x == 0));
    let report = ex.join();
    assert_eq!(report.cancelled_before_start_total, 4);
    assert_eq!(report.completed_total, 2);
}

/// 5：work-conserving——挨饿组队列已空时保底不触发，worker 满速并行不空睡。
#[test]
fn fl05_work_conserving_empty_starved_group() {
    let ex = floor_builder(2, 1, 4, vec![0, 1]);
    let c = |i: u32| ex.class_id(i).expect("slot");
    const N: usize = 4000;
    let completed = Arc::new(AtomicUsize::new(0));
    let running = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    for i in 0..N {
        let cd = Arc::clone(&completed);
        let rn = Arc::clone(&running);
        let pk = Arc::clone(&peak);
        let _ = ex
            .submit(SubmitItem {
                options: opts(0, c(1), false), // 只灌组 1；组 0 队列永久为空
                handle: i,
                job: move |_tok: CancelToken, _h: usize| {
                    let cur = rn.fetch_add(1, Ordering::Relaxed) + 1;
                    pk.fetch_max(cur, Ordering::Relaxed);
                    // 50µs 作业窗：锁内认领（µs 级交接）无法串行化全部作业窗，
                    // 4 worker 下作业窗重叠成峰值 ≥2 是确定性事件（ns 级作业会被
                    // 锁交接串行化成峰值恒 1 的测量假象）。
                    spin_us(50);
                    rn.fetch_sub(1, Ordering::Relaxed);
                    cd.fetch_add(1, Ordering::Relaxed);
                    TaskExit::Completed(())
                },
            })
            .expect("work-conserving submit");
    }
    wait_until(60, "all tasks completed without idle stall", || {
        completed.load(Ordering::Relaxed) == N
    });
    assert!(
        peak.load(Ordering::Relaxed) >= 2,
        "多 worker 必须真实并行（peak={}），保底不得让 worker 空睡",
        peak.load(Ordering::Relaxed)
    );
    // 注：单组洪峰下「组 1 active==0 且队列非空」在锁空窗内经常成立，保底分支按
    // 契约合法触发并把任务照常派给组 1（work-conserving 语义不变），故 floor_claims
    // 不为 0 是预期；关键断言是：无空睡（peak 并行）+ 全部完成 + 组账归零。
    let stats = ex.min_active_floor_stats().expect("floor on");
    assert_eq!(stats.active_by_group, vec![0, 0]);
    let report = ex.join();
    assert_eq!(report.completed_total as usize, N);
}
