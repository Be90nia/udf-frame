#![cfg(feature = "runtime")]
//! G32-D14（issue#308）：**Action payload Drop 契约的负向 subprocess 证明**。
//!
//! 契约正文 = `SyncStore` 类型文档「Action 析构义务（unwind 清理期）」：
//! 排空环 panic 的展开清理期，被摘下的队列残留载荷**在展开栈上析构**——
//! 此时 `Drop` 再 panic = 展开中二次 panic = 进程 abort。框架无法兜底
//! （`catch_unwind` 挡不住重入与二次 panic），该义务是**宿主违规边界**：
//! 本测试以子进程实测「违规 = abort」，父进程只断言异常终止（非成功且非
//! panic 退出码 101）。`tests/drop_contract_unwind.rs` 已钉锁外析构 / 真析构
//! / 重入边界三面；本文件只补「Drop panic → abort」的负向面。
//!
//! 退出码口径同 `deadline_guard_abort.rs`：abort 在 Unix 是 SIGABRT
//! （`code() == None`），Windows 是 `0xC0000409`/3——两者都不是 101。

use std::process::Command;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const CHILD_ENV: &str = "UDF_G32_DROP_PANIC_UNWIND_CHILD";
const CHILD_TEST: &str = "child_action_drop_panics_during_unwind_aborts";
const CHILD_DEADLINE: Duration = Duration::from_secs(30);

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

#[test]
fn child_action_drop_panics_during_unwind_aborts() {
    if std::env::var_os(CHILD_ENV).is_some() {
        run_child_violation();
        return;
    }

    let exe = std::env::current_exe().expect("current_exe");
    let mut child = Command::new(exe)
        .args(["--exact", CHILD_TEST, "--nocapture"])
        .env(CHILD_ENV, "1")
        .spawn()
        .expect("spawn 子进程测试二进制");
    let deadline = Instant::now() + CHILD_DEADLINE;
    loop {
        match child.try_wait().expect("try_wait") {
            Some(status) => {
                assert!(
                    !status.success(),
                    "宿主违规（Drop panic during unwind）必须异常终止（abort），实际 {status:?}"
                );
                assert_ne!(
                    status.code(),
                    Some(101),
                    "不得以普通 panic 退出：展开中二次 panic 不能被捕获，必须 abort"
                );
                return;
            }
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("Drop 违规未在 {CHILD_DEADLINE:?} 内终止子进程：abort 被绕过");
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

/// 子进程违规现场：Block 持排空权闸住 → Nested（带违规 Drop 的真实载荷）挂
/// 队列 → Block 的 reduce panic → 展开；DrainGuard 清理期摘下 Nested，其载荷
/// `Drop` 再 panic ⇒ 展开中二次 panic ⇒ abort。
fn run_child_violation() {
    use skeleton::{EffectWriter, Infallible, NoFx, Reducer, Store as _};
    use skeleton_infra::runtime::SyncStore;

    /// 违规载荷：Drop 恒 panic（该载荷只在 unwind 摘下时析构——Nested 不会
    /// 被 reduce，Boom 的 panic 先发生；因此 Drop 的唯一执行点就是清理期）。
    struct ViolatingDrop;

    impl Drop for ViolatingDrop {
        fn drop(&mut self) {
            panic!("宿主违规：展开清理期的 Drop panic（契约禁止，框架不兜底）");
        }
    }

    enum Act {
        /// reduce 内闸住、放行后 panic（制造展开）。
        Boom,
        /// 挂队列的残留：载荷带违规 Drop。
        Nested(ViolatingDrop),
    }

    struct Fixture {
        gate: Arc<Gate>,
    }

    impl Reducer for Fixture {
        type State = u64;
        type Action = Act;
        type Op = Infallible;
        fn initial(&self) -> u64 {
            0
        }
        fn reduce(&self, s: &u64, a: Act, _out: &mut EffectWriter<Act, Infallible>) -> u64 {
            match a {
                Act::Boom => {
                    self.gate.block();
                    panic!("注入：排空环 panic（触发 unwind 清理期）");
                }
                Act::Nested(_) => {
                    // 不可达：Nested 挂队列未跑即被 unwind 摘下。
                }
            }
            s + 1
        }
    }

    let gate = Gate::new();
    // Arc 共享：drainer 线程夺权闸住期间，主线程还要经 &self 准入 Nested。
    let store = Arc::new(SyncStore::new(
        Fixture {
            gate: Arc::clone(&gate),
        },
        NoFx,
    ));

    let drainer = {
        let store = Arc::clone(&store);
        std::thread::spawn(move || store.dispatch(Act::Boom))
    };
    gate.wait_entered();
    // 主线程外部准入：Nested push 挂队列（排空权在 Block 手里）——**必须用
    // try_dispatch**：legacy `dispatch` 同步等到自己的 action 完成，会与
    // 「Block 等 open、Nested 等排空」构成三方死锁；try_dispatch 只入队即返。
    let admitted = store.try_dispatch(Act::Nested(ViolatingDrop));
    assert!(
        matches!(
            admitted,
            skeleton_infra::runtime::AdmissionOutcome::Accepted
        ),
        "前置：Nested 已入队（实测 {admitted:?}）"
    );
    gate.open();
    let _ = drainer.join();
    // Nested 的 ViolatingDrop 在展开清理期 panic ⇒ 进程在到达本行前 abort。
    unreachable!("子进程必须已在展开清理期 abort");
}
