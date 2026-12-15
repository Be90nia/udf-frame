# Design Adequacy Reviews (DAR)

本目录记录 G01–G54 每组的独立设计充分性审计。总控规则见 [Issue #277](https://github.com/Be90nia/udf-frame/issues/277)。

## 状态

| 组 | DAR | 裁决 | 说明 |
|---|---|---|---|
| G01 | [G01.md](G01.md) | REFINE | Reducer 事务提交契约、State Clone bound、initial 语义与性能归属；专项票 [#278](https://github.com/Be90nia/udf-frame/issues/278) |
| G02 | [G02.md](G02.md) | REDESIGN | reducer 写权限与预算 authority 混合、EffectId namespace 默认可缺省；专项票 [#279](https://github.com/Be90nia/udf-frame/issues/279) |
| G03 | [G03.md](G03.md) | REFINE | EffectRuntime 窄类型与异步 handoff 接管语义；专项票 [#280](https://github.com/Be90nia/udf-frame/issues/280) |
| G04 | [G04.md](G04.md) | KEEP | ActionSender admission 与 Subscription teardown/in-flight 设计充分；不做无意义重构 |
| G05 | [G05.md](G05.md) | REFINE | Store dispatch 的 typed commit/reject/Deferred 结果面；专项票 [#281](https://github.com/Be90nia/udf-frame/issues/281) |
| G06 | [G06.md](G06.md) | REFINE | 全量 Vec 恢复、durability capability、snapshot watermark 与 append/flush/apply 事务协议；专项票 [#282](https://github.com/Be90nia/udf-frame/issues/282) |
| G07 | [G07.md](G07.md) | REFINE | 保留静态 sink / RAII lease / Buffered 兼容桥 / fused FragmentInto；修正 release_one 零额度重复返还；专项票 [#283](https://github.com/Be90nia/udf-frame/issues/283) |
| G08 | [G08.md](G08.md) | REFINE | 保留 Clock 双时间面与 Arc<dyn Clock>；补第三方实现者单调性契约及测试模板；专项票 [#284](https://github.com/Be90nia/udf-frame/issues/284) |
| G09–G54 | 待审计 | — | 不得用相邻组或总蓝图代替独立审计 |

## 评审纪律

- DAR 以具体源码 SHA 为基线；源码变化后，受影响结论必须复核。
- 每组分别写责任边界、真实保证、设计缺口、候选方案、决策、八维 design ceiling、测试/性能/资源验收条件。
- KEEP / REFINE / REDESIGN / N/A 是设计裁决，不是实现完成状态。
- 不运行代码的审计不得声称测试通过；不具备有效配对证据不得宣称性能提升。
- 设计缺口由设计方先解决；实现方不得通过局部补丁替设计缺口兜底。
