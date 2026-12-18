#![cfg(feature = "runtime")]
//! G32-D7（issue#308 追加审计）：`resume_deferred` 批量 waiter claim 的
//! **RAII 收口**。修复前：`claim_as_waiter` 收集进普通 `Vec`，正常循环路径才
//! 逐项 release——`drain_owned` unwind 或 `ledger.wait()` 返回 Failed 的
//! fail-visible panic 会跳过当前与剩余全部 claims。修复后：`WaiterClaimBatch`
//! RAII——任何 unwind 退出点由 `Drop` 收口剩余条目（已终局 ⇒ 归还池；未终局
//! ⇒ `waiter_release` 拒绝、绝不提前回池，随最后一个 `Arc` 消亡=安全弃权）。
//!
//! 账本「不泄漏进复用池」的行为证据：panic 后 store 继续派发，账本池的
//! debug 断言（reset 必须只见「已终局且已归还」账本）不咬——跨归属记账或
//! 复用半态账本若发生，后续 dispatch 的 debug/test 构建必红。
//!
//! D7 裁决的四测试面与本文件的对应：
//!
//! | 面 | 用例 |
//! |---|---|
//! | drain-owner panic（本线程 unwind） | `resume_deferred_unwind_releases_all_waiter_claims` |
//! | batch 第 k 条失败 + 剩余收口 | `batch_recovery_settles_remaining_claims_on_unwind` |
//! | other-thread Failed（`wait()` 见 Failed 臂） | `other_thread_failed_drain_surfaces_resume_failed_arm` |
//! | panic 后 ledger pool reuse 干净 | 三用例各自的「panic 后新派发 Completed」尾段 |
//!
//! 上浮消息语义（排空环 catch_unwind 计数后 `resume_unwind` 原样重抛）：
//! **同线程** drain-owner unwind 上浮的是 reducer 原文；`resume_deferred 恢复
//! 的记录失败` 那条只在**他线程排空**的 `wait()` Failed 臂——两用例分别钉住。
//!
//! 并发编排一律确定性握手（闸），禁 sleep 竞速；谓词轮询带 deadline 超时红。

use skeleton::{Effect, EffectWriter, Infallible, NoFx, Reducer, Store as _};
use skeleton_infra::runtime::{DispatchOutcome, SyncStore};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// 回灌深度预算（runtime 内 const 64）+ 本条链长 ⇒ 首次派发恰好停一条停放记录。
const CHAIN: u64 = 66;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    /// 无条件自指回灌：每次派发撞深度预算停 1 条；armed 时第二次进 reducer
    /// 即 panic（恢复路径失败注入）。
    Loop,
    /// 定长回灌链：hops 递减到 0 跑完；hops=CHAIN 首派恰好停 1 条。
    Chain { tag: u64, hops: u64 },
    /// 占住排空权的闸（other-thread 编排）。
    Block,
}

/// 两段闸（同 deferred_recovery 夹具形态）：进场报告 + 放行握手。
struct Gate {
    entered: (Mutex<bool>, Condvar),
    release: (Mutex<bool>, Condvar),
}

impl Gate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            entered: (Mutex::new(false), Condvar::new()),
            release: (Mutex::new(false), Condvar::new()),
        })
    }

    fn wait_entered(&self) {
        let mut g = self.entered.0.lock().unwrap();
        while !*g {
            g = self.entered.1.wait(g).unwrap();
        }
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

    fn open(&self) {
        let mut g = self.release.0.lock().unwrap();
        *g = true;
        self.release.1.notify_all();
    }
}

struct Fixture {
    /// Loop 已进 reducer 的累计次数（跨派发累计：armed 只咬「第二次起」）。
    loop_entries: AtomicU64,
    /// armed=true 时 Loop 第二次进 reducer 即 panic。
    loop_panic_armed: Arc<AtomicBool>,
    gate: Option<Arc<Gate>>,
}

impl Reducer for Fixture {
    type State = u64;
    type Action = Act;
    type Op = Infallible;

    fn initial(&self) -> u64 {
        0
    }

    fn reduce(&self, s: &u64, a: Act, out: &mut EffectWriter<Act, Infallible>) -> u64 {
        match a {
            Act::Loop => {
                let entry = self.loop_entries.fetch_add(1, Ordering::SeqCst);
                if entry >= 1 && self.loop_panic_armed.load(Ordering::SeqCst) {
                    panic!("注入：恢复路径的记录失败（fail-visible）");
                }
                out.push(Effect::Emit(Act::Loop));
            }
            Act::Chain { tag, hops } if hops > 0 => {
                let _ = tag;
                out.push(Effect::Emit(Act::Chain {
                    tag,
                    hops: hops - 1,
                }));
            }
            Act::Chain { .. } => {}
            Act::Block => self
                .gate
                .as_ref()
                .expect("Block 只在带闸的夹具里使用")
                .block(),
        }
        s + 1
    }
}

/// 夹具构造：返回 `(fixture, armed 句柄)`——armed 缺省 false，测试在
/// 「前置停放完成」后再置 true（半成品版曾初始化 true，自破前置）。
fn fixture() -> (Fixture, Arc<AtomicBool>) {
    let armed = Arc::new(AtomicBool::new(false));
    (
        Fixture {
            loop_entries: AtomicU64::new(0),
            loop_panic_armed: Arc::clone(&armed),
            gate: None,
        },
        armed,
    )
}

fn panic_text(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else {
        "<non-string>".to_string()
    }
}

/// 有界谓词等待：超时即红（禁无限等）；谓词成立前自旋让出。
fn wait_until(pred: impl Fn() -> bool, what: &'static str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !pred() {
        assert!(Instant::now() < deadline, "超时：{what}");
        thread::yield_now();
    }
}

/// D7 主用例（drain-owner panic 面）：本线程 resume 即排空 owner，恢复记录
/// 的 reducer panic 经排空环计数后 `resume_unwind` 原样上浮（**不是**
/// `resume_deferred 恢复的记录失败`——那条只属他线程排空臂）；unwind 退出点
/// 即 batch 收口点。修复前该路径跳过 waiter release（claims 悬挂、账本永不
/// 回池）；修复后池复用路径照常干净。
#[test]
fn resume_deferred_unwind_releases_all_waiter_claims() {
    let (fixture, armed) = fixture();
    let store = SyncStore::new(fixture, NoFx);

    let receipt = store.dispatch_with_receipt(Act::Loop).expect("准入");
    assert_eq!(
        receipt.wait(),
        DispatchOutcome::Deferred { retained: 1 },
        "前置：自指回灌撞深度预算停 1 条"
    );

    armed.store(true, Ordering::SeqCst);
    let result = catch_unwind(AssertUnwindSafe(|| store.resume_deferred(1)));
    let text = panic_text(result.expect_err("fail-visible panic 保持上浮（不吞）"));
    assert!(
        text.contains("注入：恢复路径的记录失败"),
        "同线程 drain-owner 上浮 reducer 原文，实际消息 = {text}"
    );
    assert_eq!(
        store.reducer_panic_count(),
        1,
        "排空环观察点计数留痕（fail-visible）"
    );

    // 收口后的存活证据：store 继续派发走账本池复用路径——池内若混入未终局/
    // 跨归属半态账本，debug/test 构建的 reset 断言必咬。
    let receipt = store
        .dispatch_with_receipt(Act::Chain { tag: 1, hops: 0 })
        .expect("panic 后准入照常");
    assert_eq!(
        receipt.wait(),
        DispatchOutcome::Completed,
        "panic 后新派发正常完成（账本池复用干净）"
    );
}

/// D7 batch 面（第 k 条失败 + 剩余收口）：三条停放（Loop 最老），批量恢复
/// 的第 1 条 panic ⇒ 本线程 unwind；剩余两条已被搬入主队列、其 claims 由
/// batch `Drop` 统一收口（未终局 ⇒ 拒绝回池=安全弃权），随后随新排空照常
/// 跑完——收口不得污染后续派发的账本归属。
#[test]
fn batch_recovery_settles_remaining_claims_on_unwind() {
    let (fixture, armed) = fixture();
    let store = SyncStore::new(fixture, NoFx);

    // 前置：Loop 一条 + Chain 两条各停 1 条。
    let first = store.dispatch_with_receipt(Act::Loop).expect("准入");
    assert_eq!(first.wait(), DispatchOutcome::Deferred { retained: 1 });
    for tag in [1u64, 2] {
        let receipt = store
            .dispatch_with_receipt(Act::Chain { tag, hops: CHAIN })
            .expect("准入");
        assert_eq!(
            receipt.wait(),
            DispatchOutcome::Deferred { retained: 1 },
            "前置：hops=CHAIN 首派恰好停 1 条"
        );
    }
    assert_eq!(store.deferred_actions(), 3, "前置：三条停放");

    armed.store(true, Ordering::SeqCst);
    let result = catch_unwind(AssertUnwindSafe(|| store.resume_deferred(usize::MAX)));
    let text = panic_text(result.expect_err("fail-visible 保持"));
    assert!(
        text.contains("注入：恢复路径的记录失败"),
        "FIFO 最老的 Loop 先跑即 panic，实际：{text}"
    );

    // 两条 Chain 已被搬入主队列（搬移不可回滚），停放区清空；账本被安全弃权
    // （未终局不回池）。下一次派发的排空环顺带跑完它们——账本池复用路径
    // 若被收口污染，debug/test 构建的 reset 断言必咬。
    assert_eq!(store.deferred_actions(), 0, "搬移已完成，停放区清空");
    armed.store(false, Ordering::SeqCst);
    let receipt = store
        .dispatch_with_receipt(Act::Chain { tag: 9, hops: 0 })
        .expect("panic 后准入照常");
    assert_eq!(
        receipt.wait(),
        DispatchOutcome::Completed,
        "主队列遗留的恢复记录随新排空跑完（池复用干净）"
    );
}

/// D7 other-thread Failed 面：T1 占住排空权期间 T2 调 `resume_deferred`——
/// 拿不到租约 ⇒ 只搬不排、逐条等账本终局；T1 的排空环吃掉恢复记录并 panic
/// （记录在他线程结算 Failed）⇒ T2 的 `wait()` 返回 Failed ⇒ resume 的
/// Failed 臂：**先按等待者身份归还**（G32-D7：fail-visible panic 不泄漏可
/// 复用账本）再 panic（`resume_deferred 恢复的记录失败`）。
#[test]
fn other_thread_failed_drain_surfaces_resume_failed_arm() {
    let gate = Gate::new();
    let armed = Arc::new(AtomicBool::new(false));
    let store = Arc::new(SyncStore::new(
        Fixture {
            loop_entries: AtomicU64::new(0),
            loop_panic_armed: Arc::clone(&armed),
            gate: Some(Arc::clone(&gate)),
        },
        NoFx,
    ));

    let receipt = store.dispatch_with_receipt(Act::Loop).expect("准入");
    assert_eq!(
        receipt.wait(),
        DispatchOutcome::Deferred { retained: 1 },
        "前置：一条 Loop 停放"
    );

    // T1 占住排空权（Block 卡闸内）。
    let blocked = {
        let store = Arc::clone(&store);
        thread::spawn(move || store.dispatch(Act::Block))
    };
    gate.wait_entered();
    armed.store(true, Ordering::SeqCst);

    // T2 恢复：拿不到租约 ⇒ 搬移后逐条等终局。搬移可观测：停放区 1→0。
    let resumer = {
        let store = Arc::clone(&store);
        thread::spawn(move || catch_unwind(AssertUnwindSafe(|| store.resume_deferred(1))))
    };
    wait_until(
        || store.deferred_actions() == 0,
        "T2 应已把停放记录搬入主队列",
    );

    // 放行 T1：Block 完成 → 排空环继续 → 吃掉恢复的 Loop（armed）→ panic；
    // Loop 记录在 T1 结算 Failed，T1 的 dispatch 原样上浮 reducer 原文。
    gate.open();
    let t1_panic = blocked
        .join()
        .expect_err("T1 的排空吃了 armed 记录，必 panic");
    assert!(
        panic_text(t1_panic).contains("注入：恢复路径的记录失败"),
        "T1 上浮 reducer 原文"
    );

    // T2 的 wait() 见 Failed ⇒ Failed 臂 panic（已 catch），消息=他线程臂。
    let t2_result = resumer
        .join()
        .expect("T2 线程本身不炸（resume 的 panic 已被 catch_unwind）");
    let text = panic_text(t2_result.expect_err("Failed 臂保持 fail-visible panic"));
    assert!(
        text.contains("resume_deferred 恢复的记录失败"),
        "他线程排空的 Failed 臂消息，实际：{text}"
    );

    // 池复用干净：两条 panic 后新派发照常完成。
    let receipt = store
        .dispatch_with_receipt(Act::Chain { tag: 1, hops: 0 })
        .expect("panic 后准入照常");
    assert_eq!(receipt.wait(), DispatchOutcome::Completed, "账本池复用干净");
}
