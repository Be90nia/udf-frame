# #337 Wake Protocol 设计文档 MANIFEST

> 本文件随 z-candidate r5.1 首建：此前各轮版本溯源见 `submission-index.md`（r1-r3）、`submission-index-r4.md` 与 `SHA256SUMS` / `SHA256SUMS-r4`。版本行格式：`z-candidate <r 版本> <主题>`。

## 版本行

- **`z-candidate r5.2 owner-backup-dual-observe`**（2026-12-22）：维护者 D-Z1/D-Z2/D-Z3/D-Z-loom 定案后的强制设计增量——Owner + 单 Backup Observer。四产物：`z-r52-design.md`（工作稿增量：Gate 双字段 owner_armed/backup + INV-BACKUP/-COVER、臂规则+B_duo overshoot 合同、P1′ 双醒/P2′ 三臂 park/P2b/E1-E3-D1-D3 账目点、五形态×角色迁移表、INV-DUAL 形式化+双撤除排除证明骨架+三攻击自查、T-ZB1..5+M-ZB-a..h、r5.1 合并表、D-Z2/D-Z3/D-Z-loom 禁止事项对照、U-ZB 系）、`z-r52-contract-amendment.md`（#52 zero-lock→O(1)+bounded synchronization / #109 Gate≠State 锁 / rustdoc 六项 / DAR MADR-lite，全待维护者确认）、`z-r52-prereg-supplement.md`（M-R52-1..4 四指标+FROZEN-PENDING FP-R52-0..4，不改 prereg 本体）、`z-r52-for-issue.md`（自足版）；`SHA256SUMS-r52`（四产物，-c 实测 0 FAILED）。总增量 59,973B ≤ 60KB 上限（双口径：60,000B 与 60KiB 均达标）；LF 全净。零产品码、零采数、零 cargo、冻结正文未动。
- **`z-candidate r5.1 B-item hardening`**（2026-12-22）：维护者四阻断 B 项（owner 退出/panic/交接证明义务）文档加固——新增 §4.5a 及时观察 lemma（H-Z，界 B_obs 六项逐项界源）、§4.5b panic 三层 catch（L1/L2/L3）顺序分析 + u0-u6 逐行论证 + 反例推演、§4.5c 交接交错矩阵（四保证 × 先/后两列 + t0-t6 焦点 cell）、附录 C 全路径锁序穷举矩阵 + C-1 六窗×C 四问自查表；§7 增补 M-Z8b-a/b/c；§2.2 P6/§4.5 两处行号锚更正（:1285 → :770-773/:790-793/:1270，申报制）。零产品码、零采数、零 cargo。交付面：`z-candidate-role-separated.md`（工作稿，增量 17.6KB）+ `z-candidate-r51-for-issue.md`（issue 自足增量版）。
- **`z-candidate r5.0`**（2026-12-22，入库 commit e944d97）：完整设计文档（§0-§13，INV-COVER+INV-PUBLISH 全时闭合，Z1-Z12，mutation 11 条）；状态 = DESIGN CANDIDATE（四阻断 A-D 开放）。
