#![cfg(feature = "runtime")]
//! G32-D8/D10（issue#308 追加审计）：close_wait 生命周期边界。
//!
//! - **D10**：`Drained` 只表示 **active queue quiescent**——停放区（deferred）
//!   非零仍可 `Drained`；闭门后 `resume_deferred` 拒绝恢复（`resumed == 0`），
//!   停放 payload 随 store 生命周期消亡、`CloseReport` 只给计数。
//! - **D8**：`close_wait_timeout` 的 deadline 只约束 `Condvar` **被动等待**；
//!   本调用成为 drain owner 时在本线程同步执行 reducer/effect/订阅回调，
//!   用户 callback 不可中断——实际耗时可超 `timeout`（结构下界断言，不设
//!   上限防 CI 噪声假红）。
//!
//! 并发编排一律确定性握手（闸），禁 sleep 竞速；D8 的 sleep 是**被测对象**
//! （慢 callback 本体），不是同步原语。

use skeleton::{Effect, EffectWriter, Infallible, NoFx, Reducer, Store as _};
use skeleton_infra::runtime::{CloseWaitOutcome, SyncStore};
use std::time::{Duration, Instant};

/// 慢 callback 时长（D8 结构下界的锚；只做下界断言）。
const SLOW_MS: u64 = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    /// 自指回灌：永远再 Emit ⇒ 首派撞深度预算停 1 条（停放非零的前置）。
    Loop,
    /// 慢 action：reduce 内睡眠 SLOW_MS（模拟不可中断的用户 callback）。
    Slow,
    /// 回灌一颗慢 action：配合 drain 预算让出，制造「队列有工作且无排空者」
    /// 的静默态——close_wait_timeout 随后在本线程夺权执行它（真 own-drainer）。
    SlowFeed,
}

struct Fixture;

impl Reducer for Fixture {
    type State = u64;
    type Action = Act;
    type Op = Infallible;

    fn initial(&self) -> u64 {
        0
    }

    fn reduce(&self, s: &u64, a: Act, out: &mut EffectWriter<Act, Infallible>) -> u64 {
        match a {
            Act::Loop => out.push(Effect::Emit(Act::Loop)),
            Act::Slow | Act::SlowFeed => std::thread::sleep(Duration::from_millis(SLOW_MS)),
        }
        s + 1
    }
}

/// D10：停放非零仍 `Drained`；闭门后拒绝恢复；payload 不从 report 恢复。
#[test]
fn drained_does_not_imply_deferred_cleared() {
    let store = SyncStore::new(Fixture, NoFx);
    let receipt = store.dispatch_with_receipt(Act::Loop).expect("准入");
    assert_eq!(
        receipt.wait(),
        skeleton_infra::runtime::DispatchOutcome::Deferred { retained: 1 },
        "前置：自指回灌停 1 条"
    );
    assert_eq!(store.deferred_actions(), 1, "前置：停放区非零");

    // active queue 已空（排空租约释放 + 主队列空）⇒ Drained，尽管停放区 = 1。
    let outcome = store.close_wait_timeout(Duration::from_secs(5));
    assert_eq!(
        outcome,
        CloseWaitOutcome::Drained,
        "D10：active 静止即 Drained"
    );
    assert_eq!(
        store.deferred_actions(),
        1,
        "D10：Drained ≠ 停放区清空（deferred payload 不被 close 消费）"
    );

    // 闭门后拒绝恢复：记录仍归 store，不偷偷放行闭门后的工作。
    let resumed = store.resume_deferred(10);
    assert_eq!(resumed.resumed, 0, "D10：闭门后 resume_deferred 拒绝恢复");
    assert_eq!(resumed.remaining, 1, "剩余口径：记录仍在停放区");
}

/// D8：deadline 只结束**本次等待**，绝不取消在跑的同步 callback。
///
/// 编排（确定性握手，非竞速）：排空线程 T1 夺租约后在 `Slow` callback（闸）
/// 内停靠——阻塞时长 >> timeout；本线程 `close_wait_timeout(1ms)` 只能以
/// `TimedOutStillRunning` 结束**自己的等待**，T1 的 callback 不被取消/中断
/// （闸仍关着=还在跑），放行后照常提交、二次等待即 `Drained`。
///
/// 「本调用成为 drain owner」的变体（静默态夺权后在本线程执行 callback）在
/// 既有排空帧内返回 `Reentrant`（等待即自等，立即返回、不等待）——该分支
/// 语义由 `close_wait.rs` 的白盒单测钉住；两个变体共享同一契约内核：
/// **deadline 是等待上限，不是 callback 的取消信号**。
#[test]
fn close_wait_timeout_does_not_cancel_running_callback() {
    use std::sync::{Arc, Condvar, Mutex};

    struct BlockGate {
        entered: (Mutex<bool>, Condvar),
        release: (Mutex<bool>, Condvar),
    }

    impl BlockGate {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                entered: (Mutex::new(false), Condvar::new()),
                release: (Mutex::new(false), Condvar::new()),
            })
        }
        fn block(&self) {
            {
                let mut g = self.entered.0.lock().unwrap();
                *g = true;
                self.entered.1.notify_all();
            }
            let mut g = self.release.0.lock().unwrap();
            while !*g {
                g = self.release.1.wait(g).unwrap();
            }
        }
        fn wait_entered(&self) {
            let mut g = self.entered.0.lock().unwrap();
            while !*g {
                g = self.entered.1.wait(g).unwrap();
            }
        }
        fn open(&self) {
            let mut g = self.release.0.lock().unwrap();
            *g = true;
            self.release.1.notify_all();
        }
    }

    struct BlockingFixture {
        gate: Arc<BlockGate>,
    }

    impl Reducer for BlockingFixture {
        type State = u64;
        type Action = Act;
        type Op = Infallible;
        fn initial(&self) -> u64 {
            0
        }
        fn reduce(&self, s: &u64, a: Act, out: &mut EffectWriter<Act, Infallible>) -> u64 {
            match a {
                // 回灌一颗慢 action：让 callback 覆盖「排空环仍在推进」的窗口。
                Act::SlowFeed => out.push(Effect::Emit(Act::Slow)),
                Act::Slow => self.gate.block(),
                Act::Loop => out.push(Effect::Emit(Act::Loop)),
            }
            s + 1
        }
    }

    let gate = BlockGate::new();
    let store = Arc::new(SyncStore::new(
        BlockingFixture {
            gate: Arc::clone(&gate),
        },
        NoFx,
    ));

    let drainer = {
        let store = Arc::clone(&store);
        std::thread::spawn(move || store.dispatch(Act::SlowFeed))
    };
    gate.wait_entered(); // 确定性：callback（闸）已进场且未放行 ⇒ 还在跑
    let started = Instant::now();
    let outcome = store.close_wait_timeout(Duration::from_millis(1));
    let waited = started.elapsed();
    assert_eq!(
        outcome,
        CloseWaitOutcome::TimedOutStillRunning,
        "D8：超时只结束等待，不声称已停（callback 未被取消）"
    );
    assert!(
        waited < Duration::from_millis(SLOW_MS),
        "等待面在 deadline 附近返回（{waited:?}），不陪 callback 睡满"
    );

    gate.open(); // 放行：callback 完整执行（未被 deadline 取消）
    drainer.join().expect("排空线程不得 panic");
    assert_eq!(
        *store.snapshot(),
        2,
        "callback 照常提交（SlowFeed + 回灌 Slow）"
    );
    assert_eq!(
        store.close_wait(),
        CloseWaitOutcome::Drained,
        "callback 完成后静止谓词成立"
    );
}
