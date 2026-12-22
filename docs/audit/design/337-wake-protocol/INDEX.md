**唯一规范入口：[`z-canonical.md`](./z-canonical.md)。** r5.3、r5.4 及全部 r5.1–r5.4.1 增量均已 superseded（逐文件状态见下方登记表），历史正文与历史 SHA256SUMS 未改动、仅供审计追溯，禁止继续作为规范条款引用。

> **索引落位说明（保护历史 SUMS）**：原 `MANIFEST.md` 被 `SHA256SUMS-r51` 第 3 行收录。本次合并严格遵守「历史 `SHA256SUMS-r5*` 与历史文件零字节改动」铁律，**完全不触碰 `MANIFEST.md`**，将唯一规范指针与 superseded 登记表落在新索引文件 `INDEX.md`。附带如实申报：在开工前基线（HEAD `029f790`、树净）上，`SHA256SUMS-r51` 的 `MANIFEST.md` 条目已预存失配（历史提交 `881645e` 向 `MANIFEST.md` 追加 r5.2 版本行时未同步 `SHA256SUMS-r51`）；本次未改动 `MANIFEST.md` 亦未改动 `SHA256SUMS-r51`。

## 唯一规范入口与历史版本状态（2026-12-22 生效；合并生效提交以本文件 git blame 与 `git log` 记录为准）

- **候选 Z 唯一规范正文**：[`z-canonical.md`](./z-canonical.md)（r5.4.1 经独立对抗审计 PASS（维护者 comment `7947510145`）后合并的唯一规范文本）。
- **规范引用规则**：自本次合并生效起，任何实现、测试、评审引用候选 Z 的协议规则一律以 `z-canonical.md` 章节号为准。下方状态为 superseded 的文件**全部仅作历史审计证据保留，不再作为活性规范引用**。

| 历史文件 | 原代际/角色 | 状态 | 取代者 | 历史字节与 SHA 清单 |
|---|---|---|---|---|
| z-candidate-role-separated.md | r5.0/r5.1 基座 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r51 可验 |
| z-candidate.for-issue.md | r5.1 贴票副本 | SUPERSEDED | z-canonical.md | 未改动（未单列于历史 SUMS，由 git diff 为零核验） |
| z-candidate-r51-for-issue.md | r5.1 贴票副本 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r51 可验 |
| z-r52-design.md | r5.2 设计增量 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r52 可验 |
| z-r52-contract-amendment.md | r5.2 合同增量 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r52 可验 |
| z-r52-prereg-supplement.md | r5.2 prereg 增量 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r52 可验 |
| z-r52-for-issue.md | r5.2 贴票副本 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r52 可验 |
| z-r53-1-empty-heap-park.md | r5.3 增量 1/5 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r53 可验 |
| z-r53-2-arm-handshake.md | r5.3 增量 2/5 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r53 可验 |
| z-r53-3-bound-downgrade.md | r5.3 增量 3/5 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r53 可验 |
| z-r53-4-dual-wake-matrix.md | r5.3 增量 4/5 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r53 可验 |
| z-r53-5-test-mutation.md | r5.3 增量 5/5 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r53 可验 |
| z-r53-for-issue.md | r5.3 贴票副本 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r53 可验 |
| z-r54-1-timeout-contract.md | r5.4 增量 1/4 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r54 可验 |
| z-r54-2-arm-lifecycle.md | r5.4 增量 2/4 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r54 可验 |
| z-r54-3-timeout-discharged-matrix.md | r5.4 增量 3/4 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r54 可验 |
| z-r54-4-self-exclusion.md | r5.4 增量 4/4 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r54 可验 |
| z-r54-for-issue.md | r5.4 贴票副本 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r54 可验 |
| z-r541-1-spurious-discharge.md | r5.4.1 增量 1/3 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r541 可验 |
| z-r541-2-l3-catch.md | r5.4.1 增量 2/3 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r541 可验 |
| z-r541-3-consistency-and-index.md | r5.4.1 增量 3/3 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r541 可验 |
| z-r541-canonical-merge-plan.md | r5.4.1 合并计划 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r541 可验 |
| z-r541-for-issue.md | r5.4.1 贴票副本 | SUPERSEDED | z-canonical.md | 未改动（未单列于历史 SUMS，由 git diff 为零核验） |

> 上表共 23 行数据行（r5.1–r5.4 计 18 行 + r5.4.1 全部 5 份 `z-r541-*.md` 计 5 行），每行状态列均为已取代标记；全部 23 个文件名均经脚本断言真实存在于本目录。

## 历史版本记录指针

- r5.0–r5.2 历史版本行原记录保留在同目录 `MANIFEST.md`（该文件保持原字节，供 `SHA256SUMS-r51` 历史审计追溯）。
- r5.1–r5.4.1 各历史校验清单：`SHA256SUMS-r51`、`SHA256SUMS-r52`、`SHA256SUMS-r53`、`SHA256SUMS-r54`、`SHA256SUMS-r541`（本次均未改动）。
- 正典正文自身哈希清单：`SHA256SUMS-canonical`（仅含 `z-canonical.md` 一行）。
