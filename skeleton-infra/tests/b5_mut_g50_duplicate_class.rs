#![cfg(feature = "pool")]
//! b5 mutation 回填（#335 B.4 尾波）：M-sclass-02 杀手——纯重复档值形态。
//!
//! batchF 复核机制缺陷：M-sclass-02 的「确定性红证据」日志实际跑的是
//! M-sclass-01 的杀手过滤器（verify/mutation-work/logs/M-sclass-02-red.log
//! 载 `acquire_rounds_up_to_the_smallest_satisfying_class`），登记杀手从未
//! 对本变异复测。登记杀手 `invalid_class_tables_fail_fast_at_construction`
//! 自带的重复档用例 `[64, 64, 1]` 尾随 (64,1) 递减对——闸松绑为 `<=`
//! （非递减）后该表仍被递减对拒绝，故不判别「纯重复档」。本测补唯一非法
//! 事实 = 相邻相等的形态：闸松绑即放行 ⇒ 红（变异被杀）。
use std::panic::{AssertUnwindSafe, catch_unwind};

use skeleton_infra::SizeClassPool;

#[test]
fn strictly_ascending_gate_rejects_pure_duplicate_class_values() {
    // 纯重复档：唯一非法事实是 (64, 64) 相邻相等——递减闸松绑为非递减时
    // 唯一放行形态（选档结果不确定 = 沉默双池，构造期 fail-fast）。
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let _ = SizeClassPool::new(vec![64, 64], 2, 2, Vec::<u8>::with_capacity);
    }));
    assert!(
        outcome.is_err(),
        "[64, 64] 重复档值必须构造期 fail-fast（严格递增，不得松绑为非递减）"
    );

    // 阳性对照：合法严格递增表照常接受（防「构造必 panic」假杀手）。
    let ok = catch_unwind(AssertUnwindSafe(|| {
        let _ = SizeClassPool::new(vec![64, 128], 2, 2, Vec::<u8>::with_capacity);
    }));
    assert!(ok.is_ok(), "严格递增表必须被接受");
}
