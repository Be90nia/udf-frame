//! G03 validation-gap 收口（issue#258）：`NoFx` 的最小直测。
//!
//! 审计（docs/audit/phase2/G01-G16-skeleton.md §G03④）：`NoFx` 本体是空函数，
//! 行为由类型律保证（`Op = Infallible` ⇒ `Run` 不可构造 ⇒ 至多收 `Cancel`），
//! 此前仅靠 ~50 处消费点编译+运行证据间接覆盖——本文件补编译期形态断言 +
//! `Cancel` 空转不 panic 两条直测。

use skeleton::{ActionSender, Effect, EffectId, EffectRuntime, Infallible, NoFx};

/// 编译期形态断言：任意 Action 词表下 `NoFx` 都实现零效果解释器端口
/// （`EffectRuntime<A, Infallible>` 的实现是全量泛型，不限于具体词表）。
#[test]
fn nofx_implements_zero_effect_runtime_for_any_action() {
    fn assert_form<A: Send>(_: &NoFx)
    where
        NoFx: EffectRuntime<A, Infallible>,
    {
    }
    assert_form::<u64>(&NoFx);
    assert_form::<String>(&NoFx);
    assert_form::<(&'static str, Vec<u8>)>(&NoFx);
}

/// 运行时形态：`NoFx` 收 `Cancel` 空转即正确（审计建议的「十行测试」），
/// 不得 panic、不回调 sender。
#[test]
fn nofx_takes_cancel_without_panicking() {
    let sender = ActionSender::<u64>::new(|_| false);
    let mut fx = NoFx;
    fx.run(
        Effect::<u64, Infallible>::Cancel {
            id: EffectId::new(1),
        },
        &sender,
    );
}
