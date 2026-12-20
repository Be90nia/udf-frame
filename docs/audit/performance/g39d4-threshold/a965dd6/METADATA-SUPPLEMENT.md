# METADATA-SUPPLEMENT（审计方缺口补记 · 2026-12-20）

按独立验收意见（#334，2026-12-20T07:30）补齐元数据缺项：

## target triple
**x86_64-pc-windows-msvc**（host 默认 target，未显式覆盖；与 #333 同机同工具链）
推导链：metadata.json environment.os=Windows-11-10.0.26200 + rustc 1.96.0 pinned host 默认。

## feature 面
**无 feature 门控**——bench 为独立 cargo 工程，依赖 `udf-skeleton`（契约层 crate，零依赖零 feature；语义锚 `skeleton::view::BindingDecl` 为该 crate 公开类型）。prereg.md §条目存储与语义锚可核。

## 其余元数据索引
- 源码 SHA（基线 a965dd62b46ba88b780476bc8ce8bfd250ca73b4）/锚点字节核对/已知噪声（含 attempt1 作废留档）：`metadata.json`
- profile（release + lto=thin + codegen-units=1）/工具链/主机/known_noise：`metadata.json` environment 节
- 阈值冻结记录（T*=200001、shape_ok=false、NO_STABLE_THRESHOLD）：`metadata.json` frozen 节 + `prereg.md` §10.1
- 三臂成本/alloc/op/bytes/op/语义输出全等：`analysis.md` + `probes_doc.json`（若在源包则已随 staging）

## 2026-12-20 第二轮补充（回应审计复算意见）

- criterion 原始 240 文件（60 组 × benchmark/estimates/sample/tukey）已入库于 criterion_raw/gh334/；训练摘要行 est_path 与其逐条对应。
- GENERATION.md：三阶段生成方法 + 确认阶段共享目标覆写+逐轮快照模型说明 + 复现命令 + attempt1 全量留档声明。
- SHA256SUMS.staged 全树重算（含新增件），为唯一权威清单。

## 2026-12-20 第二轮补充（回应审计复算意见）

- criterion 原始 240 文件（60 组 × benchmark/estimates/sample/tukey）已入库于 criterion_raw/gh334/；训练摘要行 est_path 与其逐条对应。
- GENERATION.md：三阶段生成方法 + 确认阶段共享目标覆写+逐轮快照模型说明 + 复现命令 + attempt1 全量留档声明。
- SHA256SUMS.staged 全树重算（含新增件），为唯一权威清单。
