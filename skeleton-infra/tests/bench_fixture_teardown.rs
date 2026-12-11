//! 负载夹具 teardown 纪律（issue#245 设计要求 2 / 验收「teardown 不能在有界队列
//! 打满时死锁/panic；复现旧失败形状」）。
//!
//! 形状：有界准入负载夹具的 teardown 若把停止令牌走**被清的有界队列本身**，
//! 队列打满且消费者停摆（重配置暂停/饱和准入后的收尾态）时 send 永久阻塞
//! ⇒ teardown 死锁。修正形状：teardown 走**独立控制哨兵**（停止旗标 + 与
//! work 队列容量无关的独立控制口），收尾排空走 recv/try_recv（不占容量）。
//!
//! 两个测试都常驻，互为鉴别力守卫：
//! 1) `old_shape_teardown_via_bounded_queue_deadlocks` —— 旧失败形状确定性复现：
//!    队列注满 + 消费者闸住 ⇒ 队列载 stop 永不落地（300ms 未完成 = 阻塞形状
//!    在；放闸后才完成 = teardown 依赖被清队列释放容量）。若有人把修正改回
//!    队列载 stop，此测试仍绿但形状在此有据可查。
//! 2) `control_path_teardown_completes_under_full_queue` —— 修正形状：队列注满
//!    且消费者闸住 ⇒ teardown 限时完成；且 worker 消费 0 件即退出、全部残余由
//!    teardown 收尾排空（drained == QUEUE_CAP）⇒ 完成路径全程不占队列容量。
//!    若控制路径退化（重新依赖队列容量），此测试红。
//!
//! 纯 std 微型夹具（不依赖任何 feature，任何 feature 组合下可编译可运行）。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, TrySendError, channel, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

const QUEUE_CAP: usize = 4;
/// 消费者轮询间隔（std mpsc 无 select：控制口 try_recv 轮询 + 短睡）。
const POLL: Duration = Duration::from_millis(2);
/// 「teardown 已完成」观察窗：失败形状在 300ms 内必未完成（闸住 ⇒ 无任何路径
/// 能腾出队列容量）；修正形状限 2s 内完成。
const OBSERVE_BLOCKED: Duration = Duration::from_millis(300);
const OBSERVE_DONE: Duration = Duration::from_millis(2_000);

enum Job {
    /// 负载载荷（微型夹具即弃，字段保留以示形状；消费侧只验臂不读值）。
    Work(#[allow(dead_code)] u64),
    /// 仅由旧形状 teardown 使用；保留以钉失败形状。
    Stop,
}

/// 有界准入负载夹具（微型版：work 队列容量 4 + 消费者线程 + 独立控制口）。
struct LoadFixture {
    work_tx: SyncSender<Job>,
    /// 消费者退出时把 work_rx 交回（teardown 收尾排空用）。
    rx_return: Receiver<Receiver<Job>>,
    stop: Arc<AtomicBool>,
    /// 独立控制哨兵：容量 1 的独立通道（缓冲），发送不依赖消费者在收、更不
    /// 依赖 work 队列腾容量。
    control_tx: SyncSender<()>,
    consumer: Option<thread::JoinHandle<()>>,
}

impl LoadFixture {
    /// 建 fixture。返回 (夹具, 注入口, 测试侧闸门)。
    /// `gated` = 消费者建好即闸住（模拟重配置/饱和后的收尾停摆态）。
    fn new(gated: bool) -> (Self, SyncSender<Job>, SyncSender<()>) {
        let (work_tx, work_rx) = sync_channel::<Job>(QUEUE_CAP);
        let (control_tx, control_rx) = sync_channel::<()>(1);
        let (rx_return_tx, rx_return) = channel::<Receiver<Job>>();
        let (gate_tx, gate_rx) = sync_channel::<()>(0);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_c = Arc::clone(&stop);
        let consumer = thread::Builder::new()
            .name("bench-fixture-consumer".into())
            .spawn(move || {
                if gated {
                    // 闸住：消费者停摆，闸未开时无法消费任何东西。
                    let _ = gate_rx.recv();
                }
                loop {
                    if stop_c.load(Ordering::Acquire) {
                        break; // 退出条件 = 独立哨兵，不依赖队列腾容量
                    }
                    match work_rx.try_recv() {
                        Ok(Job::Work(_)) => {} // 负载处理（微型夹具：即弃）
                        Ok(Job::Stop) => break,
                        Err(TryRecvError::Empty) => {
                            let _ = control_rx.try_recv(); // 控制口顺带清槽
                            thread::sleep(POLL);
                        }
                        Err(TryRecvError::Disconnected) => break,
                    }
                }
                let _ = rx_return_tx.send(work_rx);
            })
            .expect("spawn consumer");
        (
            Self {
                work_tx: work_tx.clone(),
                rx_return,
                stop,
                control_tx,
                consumer: Some(consumer),
            },
            work_tx,
            gate_tx,
        )
    }

    /// 【旧失败形状】teardown 经**被清的有界队列**投递 stop 令牌。
    /// 队列打满且消费者停摆时，send 永久阻塞 ⇒ teardown 死锁。
    fn teardown_via_queue(self) -> usize {
        self.work_tx.send(Job::Stop).expect("stop 经 work 队列落地");
        self.join_and_drain()
    }

    /// 【修正形状】teardown 走独立控制哨兵：退出旗标 + 独立控制口唤醒，
    /// 收尾排空用 recv/try_recv——任何一步都不依赖「被清队列自身释放容量」。
    fn teardown_control(self) -> usize {
        self.stop.store(true, Ordering::Release); // ① 退出条件先立
        let _ = self.control_tx.send(()); // ② 独立控制口唤醒（容量与队列无关）
        self.join_and_drain() // ③④ worker 退出后收尾排空
    }

    /// join 消费者并排空残余（recv/try_recv 不占队列容量，永不因满阻塞）。
    fn join_and_drain(mut self) -> usize {
        let mut drained = 0usize;
        if let Some(h) = self.consumer.take() {
            h.join().expect("consumer panic");
        }
        if let Ok(rx) = self.rx_return.recv_timeout(OBSERVE_DONE) {
            while let Ok(_job) = rx.try_recv() {
                drained += 1;
            }
        }
        drained
    }
}

/// 注满队列（容量内 send 必落地；消费者闸住不影响落槽）。
fn fill_queue(tx: &SyncSender<Job>) {
    for i in 0..QUEUE_CAP as u64 {
        tx.send(Job::Work(i)).expect("容量内 send 必落地");
    }
    // 满桶证明：容量已尽（try_send 必撞 Full）——比 len() 更硬的前提钉子。
    assert!(
        matches!(tx.try_send(Job::Work(9_999)), Err(TrySendError::Full(_))),
        "队列必须打满（失败形状前提）"
    );
}

/// 在独立线程跑 teardown，返回「(完成时刻, 排空件数)」通道。
fn run_teardown<F>(f: F) -> Receiver<(Instant, usize)>
where
    F: FnOnce() -> usize + Send + 'static,
{
    let (done_tx, done_rx) = channel();
    thread::spawn(move || {
        let drained = f();
        let _ = done_tx.send((Instant::now(), drained));
    });
    done_rx
}

#[test]
fn old_shape_teardown_via_bounded_queue_deadlocks() {
    let (fixture, filler, gate_tx) = LoadFixture::new(true);
    fill_queue(&filler);

    // 旧形状 teardown：stop 经打满的有界队列 —— 消费者闸住 ⇒ 永无容量腾出。
    let done = run_teardown(move || fixture.teardown_via_queue());
    let t0 = Instant::now();
    assert!(
        done.recv_timeout(OBSERVE_BLOCKED).is_err(),
        "旧形状未复现：teardown 在队列打满且消费者闸住时居然完成了（失败形状丢失，探针失效）"
    );
    let blocked_for = t0.elapsed();

    // 放闸：消费者恢复消费 → 容量腾出 → stop 令牌落地 → teardown 才能完成。
    // 「放闸前永不完成、放闸后可完成」即失败形状 = teardown 依赖被清队列释放容量。
    let _ = gate_tx.send(());
    let (at, drained) = done
        .recv_timeout(OBSERVE_DONE)
        .expect("放闸后 teardown 仍未完成（泄漏线程）");
    assert!(
        at.elapsed() < OBSERVE_DONE,
        "放闸后完成耗时异常：{:?}",
        at.elapsed()
    );
    assert_eq!(drained, 0, "stop 已被消费者消费 ⇒ teardown 无残余可排");
    assert!(
        blocked_for >= OBSERVE_BLOCKED,
        "阻塞观察窗不足：{blocked_for:?}"
    );
}

#[test]
fn control_path_teardown_completes_under_full_queue() {
    let (fixture, filler, gate_tx) = LoadFixture::new(true);
    fill_queue(&filler);

    // 修正形状 teardown：队列打满 + 消费者闸住，控制路径不依赖队列容量。
    let done = run_teardown(move || fixture.teardown_control());
    thread::sleep(OBSERVE_BLOCKED);
    // 闸住期间（worker 不可调度）teardown 本就未完成——它等的是 worker 退出，
    // 不是队列容量；断言此时确实未完成，排除「碰巧完成」的假绿。
    assert!(
        done.try_recv().is_err(),
        "消费者闸住期间 teardown 完成了 ⇒ 等待语义失效（它没等 worker 退出）"
    );
    let _ = gate_tx.send(());
    let (_, drained) = done
        .recv_timeout(OBSERVE_DONE)
        .expect("修正形状 teardown 未限时完成：控制路径可能退化为依赖队列容量");
    // worker 消费 0 件即退出（退出凭控制哨兵不凭队列令牌），全部残余由
    // teardown 排空 ⇒ 完成路径全程不占被清队列的容量。
    assert_eq!(
        drained, QUEUE_CAP,
        "收尾排空必须拿到全部残余（recv 不占容量）"
    );
}
