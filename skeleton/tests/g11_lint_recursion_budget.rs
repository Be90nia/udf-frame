//! G11-D1 递归深度预算验收面（#287）。
//!
//! 预算是**跨配置类型共享的线程内 TLS**：同类型递归与 A→B→A 跨类型环吃同一份
//! 预算（上限 64 层 `post_process` 嵌套）。TLS 是线程属性——同二进制内并行测试会
//! 互吃预算（深递归测试持 64 层时，邻居测试的顶层调用就是第 65 层 → 假红），故本
//! 文件全部测试经一把进程内串行闸排队（`logx` ENV_LOCK 同形纪律：const 静态
//! Mutex + 毒锁复用，零新依赖）。跨文件互不干扰：libtest 每个测试文件是独立进程，
//! TLS 各自独立。
//!
//! 「TLS 深度归零」没有直接读数口（guard 是私有面）；行为等价判据 = Err / panic
//! unwind 之后，本线程仍能跑满整份预算（64 层 Ok）——泄漏任何一格都会让满预算
//! 复跑在第 64 层变红。

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use skeleton::lint::{LintError, LintStage, clear_stages, post_process, register_stage};

/// 串行闸：预算是线程内全局，深递归测试与邻居测试不能并发（见文件头注）。
fn budget_lock() -> MutexGuard<'static, ()> {
    static BUDGET_LOCK: Mutex<()> = Mutex::new(());
    BUDGET_LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct DepthOkCfg {
    layers: u32,
    touched: bool,
}

/// 同类型递归阶段：在 `cfg.layers` 里计层，达到 `target` 停止并标记 touched。
struct RecurseOk {
    target: u32,
}

impl LintStage<DepthOkCfg> for RecurseOk {
    fn name(&self) -> &'static str {
        "recurse_ok"
    }

    fn run(&self, cfg: &mut DepthOkCfg) -> Result<(), LintError> {
        cfg.layers += 1;
        if cfg.layers >= self.target {
            cfg.touched = true;
            return Ok(());
        }
        post_process::<DepthOkCfg>(cfg)
    }
}

#[derive(Default)]
struct DepthOverCfg {
    layers: u32,
    touched: bool,
}

struct RecurseOver {
    target: u32,
}

impl LintStage<DepthOverCfg> for RecurseOver {
    fn name(&self) -> &'static str {
        "recurse_over"
    }

    fn run(&self, cfg: &mut DepthOverCfg) -> Result<(), LintError> {
        cfg.layers += 1;
        if cfg.layers >= self.target {
            cfg.touched = true;
            return Ok(());
        }
        post_process::<DepthOverCfg>(cfg)
    }
}

// ═══ 边界：恰好 64 层 Ok；第 65 层进入被拒 → Err（可恢复），被拒层零执行 ═══

#[test]
fn recursion_budget_allows_64_entries_and_rejects_the_65th() {
    let _budget = budget_lock();

    // —— 64 层：Ok，跑满预算，最深一层真的执行了 ——
    register_stage::<DepthOkCfg>(Arc::new(RecurseOk { target: 64 }));
    let mut ok = DepthOkCfg::default();
    assert_eq!(post_process(&mut ok), Ok(()));
    assert_eq!(ok.layers, 64, "预算内 64 次进入全部执行");
    assert!(ok.touched, "最深一层（第 64 层）真的执行了");
    clear_stages::<DepthOkCfg>();

    // —— 65 层：第 65 次进入被拒 → 明确 Err，不是栈溢出 ——
    register_stage::<DepthOverCfg>(Arc::new(RecurseOver { target: 65 }));
    let mut over = DepthOverCfg::default();
    let err = post_process(&mut over).expect_err("第 65 层必须被预算拒绝");
    assert!(
        err.is_recursion_depth_exceeded(),
        "超限必须是可恢复的递归 Err：{err}"
    );
    assert!(err.message().contains("64"), "错误消息自带上限数值：{err}");
    assert_eq!(
        err.stage(),
        Some("recurse_over"),
        "归属由外层编排器按报错路径补齐"
    );
    assert_eq!(over.layers, 64, "被拒层（第 65 层）阶段表零执行");
    assert!(!over.touched, "超限不修改当前层 cfg");
    clear_stages::<DepthOverCfg>();

    // —— Err unwind 后预算归还：同线程立即能再跑满 64 层（超限后再次调用正常）——
    register_stage::<DepthOverCfg>(Arc::new(RecurseOver { target: 64 }));
    let mut again = DepthOverCfg::default();
    assert_eq!(
        post_process(&mut again),
        Ok(()),
        "Err unwind 后预算必须归零"
    );
    assert!(again.touched);
    clear_stages::<DepthOverCfg>();
}

// ═══ 跨类型环：A→B→A 交替嵌套吃同一份预算 ═══

#[derive(Default)]
struct PingACfg {
    touched: bool,
}

#[derive(Default)]
struct PingBCfg {
    touched: bool,
}

/// A 阶段：计层后递归进 B。seed 的 B 值走**取出 → 解锁 → 递归 → 放回**——锁窗
/// 只覆盖取值，绝不跨递归持有：递归会重入本阶段（每个奇数深度一次），持锁跨
/// 递归 = 对自家 seed 的重入死锁（`tests/lint.rs` 头注「锁内跑用户代码 = 真实
/// 死锁」的同族坑，首版实测 600s 卡死）。每个深度拿到的是独立默认值，互不干扰。
struct StagePingA {
    layers: Arc<AtomicUsize>,
    target: usize,
    b_seed: Mutex<PingBCfg>,
}

impl LintStage<PingACfg> for StagePingA {
    fn name(&self) -> &'static str {
        "ping_a"
    }

    fn run(&self, cfg: &mut PingACfg) -> Result<(), LintError> {
        let layer = self.layers.fetch_add(1, Ordering::Relaxed) + 1;
        if layer >= self.target {
            cfg.touched = true;
            return Ok(());
        }
        let mut b =
            std::mem::take(&mut *self.b_seed.lock().unwrap_or_else(PoisonError::into_inner));
        let result = post_process::<PingBCfg>(&mut b);
        *self.b_seed.lock().unwrap_or_else(PoisonError::into_inner) = b;
        result
    }
}

/// B 阶段：计层后递归回 A（seed 纪律同 [`StagePingA`]）。
struct StagePingB {
    layers: Arc<AtomicUsize>,
    target: usize,
    a_seed: Mutex<PingACfg>,
}

impl LintStage<PingBCfg> for StagePingB {
    fn name(&self) -> &'static str {
        "ping_b"
    }

    fn run(&self, cfg: &mut PingBCfg) -> Result<(), LintError> {
        let layer = self.layers.fetch_add(1, Ordering::Relaxed) + 1;
        if layer >= self.target {
            cfg.touched = true;
            return Ok(());
        }
        let mut a =
            std::mem::take(&mut *self.a_seed.lock().unwrap_or_else(PoisonError::into_inner));
        let result = post_process::<PingACfg>(&mut a);
        *self.a_seed.lock().unwrap_or_else(PoisonError::into_inner) = a;
        result
    }
}

#[test]
fn cross_type_loop_is_bounded_by_the_shared_budget() {
    let _budget = budget_lock();

    let layers = Arc::new(AtomicUsize::new(0));
    let a_seed = Mutex::new(PingACfg::default());
    register_stage::<PingACfg>(Arc::new(StagePingA {
        layers: layers.clone(),
        target: 65,
        b_seed: Mutex::new(PingBCfg::default()),
    }));
    register_stage::<PingBCfg>(Arc::new(StagePingB {
        layers: layers.clone(),
        target: 65,
        a_seed,
    }));

    let mut a = PingACfg::default();
    let err = post_process(&mut a).expect_err("A→B→A 环必须被共享预算截断");
    assert!(
        err.is_recursion_depth_exceeded(),
        "环超限 = 递归 Err：{err}"
    );
    assert_eq!(
        layers.load(Ordering::Relaxed),
        64,
        "两型交替共 64 次进入后，第 65 次被拒且零执行"
    );
    // 内层第 64 拍是 B 型在递归时被拒 → 归属补最内层报错路径的阶段名。
    assert_eq!(err.stage(), Some("ping_b"));
    clear_stages::<PingACfg>();
    clear_stages::<PingBCfg>();

    // 环 Err unwind 后预算归还：64 层环完整跑通。
    let layers2 = Arc::new(AtomicUsize::new(0));
    let a_seed2 = Mutex::new(PingACfg::default());
    register_stage::<PingACfg>(Arc::new(StagePingA {
        layers: layers2.clone(),
        target: 64,
        b_seed: Mutex::new(PingBCfg::default()),
    }));
    register_stage::<PingBCfg>(Arc::new(StagePingB {
        layers: layers2.clone(),
        target: 64,
        a_seed: a_seed2,
    }));
    let mut a2 = PingACfg::default();
    assert_eq!(
        post_process(&mut a2),
        Ok(()),
        "跨类型环 Err unwind 后预算归零"
    );
    clear_stages::<PingACfg>();
    clear_stages::<PingBCfg>();
}

// ═══ panic unwind：预算三路归还之一（panic 不毒化预算）═══

#[derive(Default)]
struct UnwindCfg {
    layers: u32,
}

struct StagePanicAtDepth {
    panic_at: u32,
}

impl LintStage<UnwindCfg> for StagePanicAtDepth {
    fn name(&self) -> &'static str {
        "panic_at_depth"
    }

    fn run(&self, cfg: &mut UnwindCfg) -> Result<(), LintError> {
        cfg.layers += 1;
        if cfg.layers >= self.panic_at {
            panic!("故意在第 {} 层 panic（G11-D1 unwind 归还证据）", cfg.layers);
        }
        post_process::<UnwindCfg>(cfg)
    }
}

/// 满预算复跑阶段（UnwindCfg 版）：计层到 64 层停止。
struct RecurseUnwindFull;

impl LintStage<UnwindCfg> for RecurseUnwindFull {
    fn name(&self) -> &'static str {
        "recurse_full"
    }

    fn run(&self, cfg: &mut UnwindCfg) -> Result<(), LintError> {
        cfg.layers += 1;
        if cfg.layers >= 64 {
            return Ok(());
        }
        post_process::<UnwindCfg>(cfg)
    }
}

#[test]
fn panic_unwind_returns_the_budget_and_full_depth_runs_again() {
    let _budget = budget_lock();

    register_stage::<UnwindCfg>(Arc::new(StagePanicAtDepth { panic_at: 4 }));
    let mut cfg = UnwindCfg::default();
    let panicked = catch_unwind(AssertUnwindSafe(|| post_process(&mut cfg)));
    assert!(panicked.is_err(), "阶段 panic 必须原样传播");
    assert_eq!(cfg.layers, 4, "panic 发生在第 4 拍");

    // panic unwind 归还预算：清场后满预算（64 层）复跑必须完整 Ok——泄漏任何
    // 一格都会让第 64 次进入被拒。
    clear_stages::<UnwindCfg>();
    register_stage::<UnwindCfg>(Arc::new(RecurseUnwindFull));
    let mut full = UnwindCfg::default();
    assert_eq!(
        post_process(&mut full),
        Ok(()),
        "panic unwind 后预算必须归零（64 层完整跑通）"
    );
    assert_eq!(full.layers, 64);
    clear_stages::<UnwindCfg>();
}
