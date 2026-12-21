# MANIFEST — M2 P4（G40-6 mask_secrets on/off 热路径成本配对）证据包（#335 索要归档）

- 归档位置：`docs/audit/performance/g40-logfs-p4-mask/ee078ab/`
- 目录名：`ee078ab` = 产品冻结 SHA `ee078abc4dee1c5419a312f42a08169f3397de33` 7 位前缀（本包 prereg.md「冻结与隔离」钉值；同 SHA 状态臂配对，非 OLD↔NEW 代码对照；命名风格对齐 g46/g39d4 先例）
- 来源：`verify/2026-12-20-final/p4-mask/`（gitignored 一次性夹具区）
- 预注册：本包 `prereg.md`（单 ID 2026-12-20-g40p6-mask-onoff，v1.1 采集前冻结；「预注册先于采数」以 mtime 序为证）
- 判定：`results.md` —— C1 128b commit +15.06%（CHANGE-CONFIRMED，压线 MDE 0.13976 如实申报）；C2 4kib commit +89.71%；C3 api 128b +76.82%；方向全部与预注册一致；漂移哨兵全过；12/12 有效配对 ×3 比较

## 生成命令（从源重建本包）

1. 整包拷贝 `verify/2026-12-20-final/p4-mask/`（prereg.md / results.md / reproduce.sh / analysis.json / pairs.csv / logs/ / raw/）。
2. 剔除源包自带 `SHA256SUMS`（verify 侧口径，654 条、自排除、LF）；全部文本 CRLF→LF 归一（源区仅 3 件 CRLF：analysis.json / pairs.csv / logs/rotation.csv，Windows python 输出；其余 651 件源即 LF）。
3. 追加本 MANIFEST.md；按归档树字节重生成 `SHA256SUMS`（相对包根、按路径排序、自排除；生成后归档内文件不再改动）。

## 包含/剔除清单

- 包含（654 件）：预注册单、结果报告、复现脚本、统计判定（analysis.json）、逐对明细（pairs.csv）、逐 run 双流日志与漂移台账（logs/）、逐 run criterion 原生 JSON（raw/，benchmark/estimates/sample/tukey）。
- 业务剔除：无——源包与 gh-333 归档（g40-log-fs）同构，即成品证据包。
- 口径替换：源包自带 SHA256SUMS 由本归档版替换（新增 MANIFEST.md + 3 件 EOL 归一需按归档树字节重生成）；其余 651 件逐文件 SHA256 与源包旧清单逐条比对全等（打包时已验）。
- 驱动/分析脚本（run_collect_m2.py、analyze_m2.py、env.json）在 verify 侧 `2026-12-20-final/` 根，不在本包（同 gh-333 先例：reproduce.sh 按路径引用）。
attempt0 INVALID 弃样存档（`.discarded/`，prereg P-14 处置）在 `m2-iso/crit-home/`，已随 criterion 旁证包入库（见 `g40-logfs-p3p4-criterion-raw/ee078ab/`）。

## 审计方复算指引

1. `reproduce.sh`：`git archive ee078ab` 快照重建（TU/Cargo.toml SHA256 钉值断言）→ 构建 → 采集 → 判定；判定协议、MDE、判定序读本包 `prereg.md`。
2. 配对明细读 `pairs.csv`；统计读 `analysis.json`；结论与诚实边界（含采集事故处置）读 `results.md`。
3. 字节校验：包根执行 `sha256sum -c SHA256SUMS`。
