# MANIFEST — M2 P4（G40-6 mask_secrets on/off 热路径成本配对）证据包（#335 索要归档）

- 归档位置：`docs/audit/performance/g40-logfs-p4-mask/ee078ab/`
- 目录名：`ee078ab` = 产品冻结 SHA `ee078abc4dee1c5419a312f42a08169f3397de33` 7 位前缀（本包 prereg.md「冻结与隔离」钉值；同 SHA 状态臂配对，非 OLD↔NEW 代码对照；命名风格对齐 g46/g39d4 先例）
- 来源：`verify/2026-12-20-final/p4-mask/`（gitignored 一次性夹具区）
- 预注册：本包 `prereg.md`（单 ID 2026-12-20-g40p6-mask-onoff，v1.1 采集前冻结；「预注册先于采数」以 mtime 序为证）
- 判定：`results.md` —— C1 128b commit +15.06%（CHANGE-CONFIRMED，压线 MDE 0.13976 如实申报）；C2 4kib commit +89.71%；C3 api 128b +76.82%；方向全部与预注册一致；漂移哨兵全过；12/12 有效配对 ×3 比较

## 生成命令（从源重建本包）

1. 整包拷贝 `verify/2026-12-20-final/p4-mask/`（prereg.md / results.md / reproduce.sh / analysis.json / pairs.csv / logs/ / raw/）。
2. 剔除源包自带 `SHA256SUMS`（verify 侧口径，654 条、自排除、LF）；全部文本 CRLF→LF 归一（源区仅 3 件 CRLF：analysis.json / pairs.csv / logs/rotation.csv，Windows python 输出；其余 651 件源即 LF）。
3. 追加本 MANIFEST.md；按归档树字节重生成 `SHA256SUMS`（相对包根、按路径排序、自排除；生成后归档内文件不再改动——2026-12-21 起的再改动见文末修订记录）。

## 包含/剔除清单

- 包含（659 件）：预注册单、结果报告、复现脚本、统计判定（analysis.json）、逐对明细（pairs.csv）、逐 run 双流日志与漂移台账（logs/）、逐 run criterion 原生 JSON（raw/，benchmark/estimates/sample/tukey）、复现链补全套件（tools/，2026-12-21 追加）。
- 业务剔除：无——源包与 gh-333 归档（g40-log-fs）同构，即成品证据包。
- 口径替换：源包自带 SHA256SUMS 由本归档版替换（新增 MANIFEST.md + 3 件 EOL 归一需按归档树字节重生成）；其余 651 件逐文件 SHA256 与源包旧清单逐条比对全等（打包时已验）。
- 驱动/分析脚本与环境快照、实验 TU 与 [[bench]] 声明节快照：本包 `tools/`
  （2026-12-21 gh-335 审计复核追加，两包同一套；明细见文末修订记录）。
attempt0 INVALID 弃样存档（`.discarded/`，prereg P-14 处置）在 `m2-iso/crit-home/`，已随 criterion 旁证包入库（见 `g40-logfs-p3p4-criterion-raw/ee078ab/`）。

## 审计方复算指引

1. `reproduce.sh`：`git archive ee078ab` 快照重建（TU/Cargo.toml SHA256 钉值断言）→ 构建 → 采集 → 判定；判定协议、MDE、判定序读本包 `prereg.md`。
2. 配对明细读 `pairs.csv`；统计读 `analysis.json`；结论与诚实边界（含采集事故处置）读 `results.md`。
3. 字节校验：包根执行 `sha256sum -c SHA256SUMS`。

## 修订记录

- **2026-12-21（gh-335 审计复核：M2 复现链补全）**：追加 `tools/` 五件——
  run_collect_m2.py、analyze_m2.py（两包同一套；与原始会话脚本差异仅工作区
  路径自适配与输出行尾钉 LF，统计与判定逻辑逐行未动）、env.json（原始采集
  会话环境快照，行尾 CRLF→LF 归一；本机绝对路径仅存档取证，复现重跑在
  `repro-collect/` 生成新快照，不改此件）、infra_g40_p3p4.rs（实验 TU 字节级
  快照，SHA256 = prereg 钉值 `48bfce34…`）、cargo-bench-decl.toml（iso
  Cargo.toml [[bench]] 声明节字节级快照；插回 `[lints.clippy]` 前即复现钉值
  `948a3d8a…`——节内「不入库」注释为隔离副本时代原文，随字节快照保留，现指
  不入主仓，本包 tools/ 为 gh-335 入库例外）。`reproduce.sh` 重写为自足版：
  路径 A 判定复算仅靠归档件 + tools/（干净提取树实证：重建件与归档判定件
  逐字节一致），路径 B 完整采集复现列明本机依赖（Windows、rustup 1.96.0、
  本仓 checkout、git archive ee078ab 快照重建 + TU/声明节回植）。本 MANIFEST
  与 results.md 同步更正陈旧 verify 侧路径引用。raw/、logs/、pairs.csv、
  analysis.json、prereg.md 历史证据零改动；SHA256SUMS 按归档树字节重生成
  （相对包根、按路径排序、自排除，口径不变）。

