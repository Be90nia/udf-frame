# 依赖图与分阶段执行序（execution-order）

> 对应 GH issue #244 交付物 4。票位：P0 #246 → P1 #247–#250 → P2 #251–#253；#244（本台账四件套）/ #245（性能证据基础设施）为前置。
> gh↔bd 映射见 `verify/2026-12-11-roadmap/gh-to-bd.tsv`。

## 依赖图

```mermaid
graph TD
    subgraph 前置
        I244["#244 总控台账（inventory/scorecard/defects/execution-order）"]
        I245["#245 可复现基准与证据体系"]
    end
    subgraph P0
        I246["#246 Journal 恢复/发布耐久性（P0）"]
    end
    subgraph P1
        I247["#247 ViewBridge 扫描与跨语言 wire"]
        I248["#248 资源预算统一与池碎片"]
        I249["#249 FxScope/ShutdownCoordinator 生命周期确定性证明"]
        I250["#250 Effect 组合与延迟工作有界化"]
    end
    subgraph P2
        I251["#251 Cache/Scheduler/Retry/RateLimit/Backoff"]
        I252["#252 Config/FSX/Logging/Tracing/Audit 投递契约"]
        I253["#253 skeleton 契约与 feature gate 兼容审计"]
    end

    I244 --> I253
    I244 --> I246
    I245 --> I247
    I245 --> I248
    I245 --> I250
    I245 --> I251
    I245 --> I252
    I246 --> I253
    I247 --> I253
    I248 --> I253
    I249 --> I253
    I250 --> I253
```

依赖说明：

- **#244 → 一切专项票**：每票回链 #244 并按其评分口径验收；#253 的 semver diff 以 inventory 为基线（D-253-1）。
- **#245 → #247/#248/#250/#251/#252**：这些票的验收含「before/after 基准证据」（O(N) 证明、配额方案对比、宽度矩阵内存峰值、contention/昂贵 trait 基准、disabled 开销基准），无基准设施则验收不可判。#246 的故障注入矩阵是正确性证据，不强依赖 #245。
- **#246/#247/#248/#249/#250 → #253**：#253 的契约完备性核对与 feature-gate 兼容审计收尾需各域语义先定稿（journal 耐久词、view wire、池预算轴、fx 线性化点、组合预算语义都是契约文本的输入）。
- **无相互依赖的 P1 四票**（文件所有权互斥，可并行）：#247=view.rs、#248=objpool/size_class_pool/memgov、#249=fx.rs/shutdown.rs、#250=compose*.rs/runtime.rs（收据面）。

## 分阶段执行序

| 阶段 | 票 | 并行度 | 退出条件（验收锚点） |
|---|---|---|---|
| 前置（已在收口） | #244（本四件套）、#245 | 2 并行 | 清单/评分/台账/执行序齐且抽查过；#245 基准 manifest + teardown 修复 |
| **P0** | #246 | 单票先行 | 故障注入矩阵全绿；恢复截断先持久再可写；发布耐久按 OS 落地；8 维评分附证据 |
| **P1** | #247、#248、#249、#250 | 4 并行（域互斥） | 各票验收清单逐条过：O(N)+基准 / 预算轴命名+无泄漏 / 线性化点+确定性竞态测试 / 宽度预算+panic 安全 |
| **P2** | #251、#252、#253 | 3 并行 | 锁内用户代码契约+reentrancy 证据 / 深度治理+TOCTOU 威胁模型+脱敏矩阵 / semver 门+consumer fixtures+依赖树证明 |
| 收尾 | #244 终版报告 | 单票 | 逐 feature×逐维度终分（非聚合分）；每个 10/10 有 source+test+benchmark 三证 |

排序依据：#246 是唯一 P0（持久化正确性，缺陷窗口真实存在）；P1 四票均为「有证据的缺陷/风险」且互不阻塞；P2 三票以验证缺口与机制缺口为主，且部分验收依赖 P1 定稿的契约词。

## 附录：外部对标（审计方法论）

1. **cargo-semver-checks** — <https://github.com/obi1kenobi/cargo-semver-checks>（T2，公开面 diff 方法论）。
   对公开面做 semver 违规检测：对基线与当前版本各生成 rustdoc JSON，用 trustfall 查询比对符号级差异（lint 型规则库）。
   与我们做法的差异：它只回答「两个版本间公开面是否破坏兼容」（diff 视角），不产出逐 feature 的质量评分与证据台账；我们的 inventory 是**绝对快照 + 质量维度**，可把它作为 D-253-1 的 CI 门工具（快照间自动 diff）。
2. **cargo-public-api** — <https://github.com/cargo-public-api/cargo-public-api>（T2，公开面枚举）。
   直接从 rustdoc JSON 枚举 crate 公开 API 并支持 release/commit 间 diff——与我们「从 main 重建清单」同源，但机器生成、可进 CI。
   差异：它输出符号清单本身，不含 feature 门控语义与质量评分；我们手工清单的「门控列 + 组行」是它不覆盖的部分。可作为 inventory 再生成的交叉校验器。
3. **Rust API Guidelines** — <https://rust-lang.github.io/api-guidelines/>（T1/T2，C-* checklist：naming/documentation 等）。
   差异：它是「应然」规范清单（命名、文档、示例约定），不核「实然」；用于 #253 的契约文档完备性核对（D-253-4）与 inventory 简述列的措辞基准，不提供评分机制。
