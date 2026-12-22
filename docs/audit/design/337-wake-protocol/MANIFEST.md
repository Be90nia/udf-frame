# #337 Wake Protocol 设计文档 MANIFEST

> 本文件随 z-candidate r5.1 首建：此前各轮版本溯源见 `submission-index.md`（r1-r3）、`submission-index-r4.md` 与 `SHA256SUMS` / `SHA256SUMS-r4`。版本行格式：`z-candidate <r 版本> <主题>`。

## 版本行

- **`z-candidate r5.1 B-item hardening`**（2026-12-22）：维护者四阻断 B 项（owner 退出/panic/交接证明义务）文档加固——新增 §4.5a 及时观察 lemma（H-Z，界 B_obs 六项逐项界源）、§4.5b panic 三层 catch（L1/L2/L3）顺序分析 + u0-u6 逐行论证 + 反例推演、§4.5c 交接交错矩阵（四保证 × 先/后两列 + t0-t6 焦点 cell）、附录 C 全路径锁序穷举矩阵 + C-1 六窗×C 四问自查表；§7 增补 M-Z8b-a/b/c；§2.2 P6/§4.5 两处行号锚更正（:1285 → :770-773/:790-793/:1270，申报制）。零产品码、零采数、零 cargo。交付面：`z-candidate-role-separated.md`（工作稿，增量 17.6KB）+ `z-candidate-r51-for-issue.md`（issue 自足增量版）。
- **`z-candidate r5.0`**（2026-12-22，入库 commit e944d97）：完整设计文档（§0-§13，INV-COVER+INV-PUBLISH 全时闭合，Z1-Z12，mutation 11 条）；状态 = DESIGN CANDIDATE（四阻断 A-D 开放）。
