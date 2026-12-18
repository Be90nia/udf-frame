//! G11-D2 事务化后处理 + G11-D3 错误 ordinal 验收面（#287）。
//!
//! 隔离纪律同 `tests/lint.rs`：每个测试私有 newtype 作 `C`（注册表按 `TypeId`
//! 分槽，libtest 并行跑不串味）。本文件所有调用深度 ≤ 2（递归预算 64 远够），
//! 无需串行闸。

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use skeleton::lint::{
    LintError, LintStage, clear_stages, post_process, post_process_transactional, register_stage,
};

// ═══ G11-D2：事务化 helper ═══

#[derive(Clone, Default, Debug, PartialEq)]
struct TxCommitCfg {
    retries: u32,
}

struct ClampRetries;

impl LintStage<TxCommitCfg> for ClampRetries {
    fn name(&self) -> &'static str {
        "clamp_retries"
    }

    fn run(&self, cfg: &mut TxCommitCfg) -> Result<(), LintError> {
        cfg.retries = cfg.retries.min(9);
        Ok(())
    }
}

/// 全成功：副本上的改动提交回原 cfg。
#[test]
fn transactional_commits_only_after_full_success() {
    register_stage::<TxCommitCfg>(Arc::new(ClampRetries));
    let mut cfg = TxCommitCfg { retries: 99 };
    assert_eq!(post_process_transactional(&mut cfg), Ok(()));
    assert_eq!(cfg.retries, 9, "全部成功后副本写回原 cfg");
    clear_stages::<TxCommitCfg>();
}

#[derive(Clone, Default, Debug, PartialEq)]
struct TxAbortCfg {
    port: u16,
}

struct FillPort;

impl LintStage<TxAbortCfg> for FillPort {
    fn name(&self) -> &'static str {
        "fill_port"
    }

    fn run(&self, cfg: &mut TxAbortCfg) -> Result<(), LintError> {
        cfg.port = 8080; // 先改后败：事务版必须把这个改动连同副本一起丢弃
        Ok(())
    }
}

struct RejectPort;

impl LintStage<TxAbortCfg> for RejectPort {
    fn name(&self) -> &'static str {
        "reject_port"
    }

    fn run(&self, _cfg: &mut TxAbortCfg) -> Result<(), LintError> {
        Err(LintError::new("端口被占"))
    }
}

/// 中途 Err：原 cfg 完全不变（副本上已发生的 partial mutation 不外漏）。
#[test]
fn transactional_error_leaves_original_untouched() {
    register_stage::<TxAbortCfg>(Arc::new(FillPort));
    register_stage::<TxAbortCfg>(Arc::new(RejectPort));
    let mut cfg = TxAbortCfg { port: 0 };
    let err = post_process_transactional(&mut cfg).expect_err("第二阶段必须失败");
    assert_eq!(err.stage(), Some("reject_port"));
    assert_eq!(
        cfg,
        TxAbortCfg { port: 0 },
        "Err 时原 cfg 保持调用前原值（fill_port 在副本上的改动被丢弃）"
    );
    clear_stages::<TxAbortCfg>();
}

#[derive(Default, Debug)]
struct TxClonePanicCfg {
    value: u32,
}

impl Clone for TxClonePanicCfg {
    fn clone(&self) -> Self {
        panic!("C::clone 故意炸（G11-D2：Clone panic 传播且原 cfg 不动）");
    }
}

/// Clone panic：原样传播（helper 不 catch），且原 cfg 不动（克隆发生在任何阶段
/// 执行之前，panic 时副本从未写回）。
#[test]
fn transactional_clone_panic_propagates_and_leaves_original_untouched() {
    let mut cfg = TxClonePanicCfg { value: 7 };
    let panicked = catch_unwind(AssertUnwindSafe(|| post_process_transactional(&mut cfg)));
    assert!(panicked.is_err(), "Clone panic 必须原样传播");
    assert_eq!(cfg.value, 7, "Clone panic 时原 cfg 不变");
}

#[derive(Default, Debug)]
struct PartialCfg {
    trace: Vec<&'static str>,
}

struct PushTrace(&'static str);

impl LintStage<PartialCfg> for PushTrace {
    fn name(&self) -> &'static str {
        "push_trace"
    }

    fn run(&self, cfg: &mut PartialCfg) -> Result<(), LintError> {
        cfg.trace.push(self.0);
        Ok(())
    }
}

struct FailTrace;

impl LintStage<PartialCfg> for FailTrace {
    fn name(&self) -> &'static str {
        "fail_trace"
    }

    fn run(&self, _cfg: &mut PartialCfg) -> Result<(), LintError> {
        Err(LintError::new("boom"))
    }
}

/// 对照锚：原地 `post_process` 保留 partial mutation 语义（D2 决策——原地版不动，
/// 事务化是 opt-in 而非替换）。
#[test]
fn plain_post_process_still_keeps_partial_mutations() {
    register_stage::<PartialCfg>(Arc::new(PushTrace("a")));
    register_stage::<PartialCfg>(Arc::new(FailTrace));
    let mut cfg = PartialCfg::default();
    assert!(post_process(&mut cfg).is_err());
    assert_eq!(cfg.trace, ["a"], "原地版保留短路前已发生的改动");
    clear_stages::<PartialCfg>();
}

// ═══ G11-D3：重复名阶段的 ordinal 定位 ═══

#[derive(Default)]
struct OrdDupCfg;

/// 恒 Ok 的同名阶段。
struct DupFirst;

impl LintStage<OrdDupCfg> for DupFirst {
    fn name(&self) -> &'static str {
        "dup"
    }

    fn run(&self, _cfg: &mut OrdDupCfg) -> Result<(), LintError> {
        Ok(())
    }
}

/// 恒 Err 的同名阶段。
struct DupSecond;

impl LintStage<OrdDupCfg> for DupSecond {
    fn name(&self) -> &'static str {
        "dup"
    }

    fn run(&self, _cfg: &mut OrdDupCfg) -> Result<(), LintError> {
        Err(LintError::new("第二个炸"))
    }
}

/// 两个同名阶段分别失败，ordinal 准确定位；`stage()` 名字面与 Display 保持兼容。
#[test]
fn duplicate_names_distinguished_by_stage_ordinal() {
    // 后注册者失败 → ordinal 1。
    register_stage::<OrdDupCfg>(Arc::new(DupFirst));
    register_stage::<OrdDupCfg>(Arc::new(DupSecond));
    let mut cfg = OrdDupCfg;
    let err = post_process(&mut cfg).expect_err("DupSecond 必须失败");
    assert_eq!(err.stage(), Some("dup"), "旧 stage() 名字面兼容");
    assert_eq!(
        err.stage_ordinal(),
        Some(1),
        "同名阶段靠注册序定位（后者 = 1）"
    );
    assert_eq!(err.to_string(), "dup: 第二个炸", "Display 格式不变");
    clear_stages::<OrdDupCfg>();

    // 前注册者失败 → ordinal 0（清场重注册，序号重计）。
    register_stage::<OrdDupCfg>(Arc::new(DupSecond));
    register_stage::<OrdDupCfg>(Arc::new(DupFirst));
    let mut cfg2 = OrdDupCfg;
    let err2 = post_process(&mut cfg2).expect_err("DupSecond 必须失败");
    assert_eq!(err2.stage(), Some("dup"));
    assert_eq!(err2.stage_ordinal(), Some(0), "前者 = 0");
    assert_eq!(err2.to_string(), "dup: 第二个炸");
    clear_stages::<OrdDupCfg>();
}

#[derive(Default)]
struct OrdAuthoredCfg;

struct OkNoop;

impl LintStage<OrdAuthoredCfg> for OkNoop {
    fn name(&self) -> &'static str {
        "ok_noop"
    }

    fn run(&self, _cfg: &mut OrdAuthoredCfg) -> Result<(), LintError> {
        Ok(())
    }
}

struct AuthorErr;

impl LintStage<OrdAuthoredCfg> for AuthorErr {
    fn name(&self) -> &'static str {
        "author_err"
    }

    fn run(&self, _cfg: &mut OrdAuthoredCfg) -> Result<(), LintError> {
        Err(LintError::new("缺 port"))
    }
}

/// 阶段内构造的错误（不带归属）由编排器补齐 stage 与 ordinal。
#[test]
fn stage_authored_error_gets_ordinal_from_orchestrator() {
    register_stage::<OrdAuthoredCfg>(Arc::new(OkNoop));
    register_stage::<OrdAuthoredCfg>(Arc::new(AuthorErr));
    let mut cfg = OrdAuthoredCfg;
    let err = post_process(&mut cfg).expect_err("AuthorErr 必须失败");
    assert_eq!(err.stage(), Some("author_err"));
    assert_eq!(err.stage_ordinal(), Some(1));
    assert!(
        !err.is_recursion_depth_exceeded(),
        "普通校验失败不是递归超限"
    );
    clear_stages::<OrdAuthoredCfg>();
}

#[derive(Default)]
struct OrdOuterCfg;

#[derive(Default)]
struct OrdInnerCfg;

struct InnerNoop;

impl LintStage<OrdInnerCfg> for InnerNoop {
    fn name(&self) -> &'static str {
        "inner_noop"
    }

    fn run(&self, _cfg: &mut OrdInnerCfg) -> Result<(), LintError> {
        Ok(())
    }
}

struct InnerFail;

impl LintStage<OrdInnerCfg> for InnerFail {
    fn name(&self) -> &'static str {
        "inner_fail"
    }

    fn run(&self, _cfg: &mut OrdInnerCfg) -> Result<(), LintError> {
        Err(LintError::new("内层炸"))
    }
}

/// 外层阶段传播嵌套 post_process 的错误：内层归属（stage + ordinal）不被外层
/// 覆盖（外层 runner 在 ordinal 0，错误 ordinal 仍是内层的 1）。
#[test]
fn nested_error_keeps_inner_ordinal() {
    struct OuterRunner;

    impl LintStage<OrdOuterCfg> for OuterRunner {
        fn name(&self) -> &'static str {
            "outer_runner"
        }

        fn run(&self, _cfg: &mut OrdOuterCfg) -> Result<(), LintError> {
            let mut inner = OrdInnerCfg;
            post_process(&mut inner)
        }
    }

    register_stage::<OrdInnerCfg>(Arc::new(InnerNoop));
    register_stage::<OrdInnerCfg>(Arc::new(InnerFail));
    register_stage::<OrdOuterCfg>(Arc::new(OuterRunner));
    let mut outer = OrdOuterCfg;
    let err = post_process(&mut outer).expect_err("内层 InnerFail 必须失败");
    assert_eq!(err.stage(), Some("inner_fail"), "嵌套错误保留内层归属");
    assert_eq!(
        err.stage_ordinal(),
        Some(1),
        "ordinal 同样不被外层覆盖（外层 runner 是 0）"
    );
    assert!(!err.is_recursion_depth_exceeded());
    clear_stages::<OrdInnerCfg>();
    clear_stages::<OrdOuterCfg>();
}
