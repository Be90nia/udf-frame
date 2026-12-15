# G21 fsx 域首轮基线（first-baseline-2f42d5cc411a）

- 单 ID：g21-fsx-first-baseline（无配对 ⇒ 无 OLD↔NEW；单侧登记形态，preregistration=none）
- 关联：#276 P0-A G21；bd udf-frame-zhbu；manifest 逻辑 ID `stdext/fsx_paths`（口径 7）
- 预注册单：无（纯首轮基线——登记不判定；后续任何配对比较须新建预注册单，禁就地改单）
- 会话：2026-12-15T12:08:31+08:00 → 12:08:47（单次连续 run，rc=0，CRITERION_HOME 重定向实测生效）
- 跑法：`cargo +1.96.0 bench -p udf-std-ext --features random --bench std_ext -- fsx_paths`（manifest 口径 7）

## 臂清单 ↔ issue G21 原文对照（8 臂：host 7 + unix 1）

| 臂 | issue G21 轴 | 本机样本 | CI unix 矩阵 |
|---|---|---|---|
| normalize_lexical_d1/d8/d32 | 路径深度/长度（归一 API 深度 N=1/8/32） | 各 20 | 同源跑 |
| atomic_write_512b | atomic write 512B | 20 | 同源跑 |
| atomic_write_64kib | atomic write 64KiB | 20 | 同源跑 |
| atomic_write_1mib | atomic write 1MiB | 20 | 同源跑 |
| metadata_read | metadata（+permissions 位读取面） | 20 | 同源跑 |
| symlink_metadata_read | symlink（#[cfg(unix)]） | 0（Windows 免特权建链面不存在，臂不注册=显式 skip） | ✓ 仅 unix 注册 |

> 派单注：派单估「+4-6 臂」，实际按 issue G21 清单逐项落 8 臂（归一 3 + atomic 3 + metadata 1 + symlink 1）——清单逐项各一臂，含梯度档。

## 基线读数（criterion estimates.json；percentile=sample.json 逐样本 times/iters 比值 nearest-rank）

| 臂 | 采样数 | 中位 ns | mean ns | MAD ns | 中位 95% CI | p50/p95/p99 (per-op ns) | 吞吐（中位） |
|---|---|---|---|---|---|---|---|
| normalize_lexical_d1 | 20 | 191.6 | 191.6 | 1.2 | [190.7, 192.0] | 191.4 / 193.4 / 197.7 | N/A（无 throughput 语义） |
| normalize_lexical_d8 | 20 | 726.0 | 725.6 | 4.9 | [723.0, 728.4] | 725.3 / 732.5 / 735.2 | N/A（无 throughput 语义） |
| normalize_lexical_d32 | 20 | 1,952.8 | 1,956.0 | 8.5 | [1,948.4, 1,956.2] | 1,952.6 / 1,978.3 / 2,005.2 | N/A（无 throughput 语义） |
| atomic_write_512b | 20 | 3,123,039.0 | 3,213,767.1 | 142,234.9 | [3,046,329.2, 3,398,765.4] | 3,111,725.0 / 3,519,512.5 / 3,573,378.6 | 150.28 KiB/s |
| atomic_write_64kib | 20 | 2,229,711.6 | 2,242,523.0 | 45,845.6 | [2,215,100.9, 2,260,634.0] | 2,226,275.0 / 2,340,933.3 / 2,390,873.3 | 28.000 MiB/s |
| atomic_write_1mib | 20 | 5,225,750.8 | 5,196,065.4 | 178,869.8 | [5,095,514.6, 5,285,450.0] | 5,218,340.0 / 5,461,550.0 / 5,462,700.0 | 193.34 MiB/s |
| metadata_read | 20 | 28,356.0 | 28,312.9 | 522.2 | [27,972.4, 28,689.4] | 28,216.6 / 28,937.2 / 28,963.8 | 35.339 Kelem/s |

> 数值口径：中位/mean/MAD/CI=criterion estimates.json；stdout bracket 的中位点为 slope 估计，与 estimates median 略差属 estimator 语义（两源均留 raw/）。全部臂非零非 NaN。

## 表征观察（首轮基线只登记，不归因不判定）

1. **归一深度梯度**：192 ns → 726 ns（d8）→ 1953 ns（d32）。d8/d1≈3.8×、d32/d1≈10.2×，次线性于组件数——normalize_lexical 每调用固定 2 次分配（组件栈+输出 PathBuf，paths_alloc.rs 事件口径）摊薄后组件增量成本低于调用基数。具体线性分解留给后续配对实验。
2. **atomic write 非单调**：512b（3.12 ms）慢于 64KiB（2.23 ms）慢序反常——sync_all 固定底价主导 + 机械盘方差面；1MiB（5.23 ms）≈ 64KiB×2.3，数据量增量次线性。本机为机械盘（会话漂移哨兵条款的历史面），小档差异是否稳定复现交后续配对实验。
3. **metadata ~28.4 µs**：目录元数据读面在本机机械盘 + 热页缓存声明下如实记录（SSD 机器通常 ns~µs 级；跨机绝对值不可对标——本仓口径只报本机锚）。

## 平台分层与声明面

- **7 臂双平台同源**：fsx/paths 模块纯 std、无 feature 门、无平台门；Windows 本机跑的面即 unix 平台同代码面（symlink 臂除外）。
- **symlink 臂**：`#[cfg(unix)]` 注册（`std::fs::symlink_metadata`，lstat 不穿链接=TOCTOU 安全面）。Windows 免特权建链面不存在（CreateSymbolicLink 需特权/开发者模式）——臂不注册 = 显式 skip，非静默缺。
- **热/冷缓存**：metadata 与 atomic write 均为热面；OS 页/元数据缓存不受 API 面控制，冷面不硬造（issue『热/冷缓存』项的如实申报）。normalize_lexical 纯 CPU 与缓存无关。
- **TOCTOU**：『不以吞吐牺牲 TOCTOU 安全边界』落实——atomic_write 臂测完整协议（临时件+sync_all+rename，不剥装甲换吞吐）；symlink 臂测不穿链接面。

## 正确性闸与门禁记录

- 臂内：atomic_write 三臂 `Result::expect`（计时区段内，io 错误即 panic）+ 每臂一次性预检写读回逐字节比对（计时区段外，`--list` 模式同样执行）；metadata 臂 expect+is_file。采集全程 rc=0。
- 解析器预检（manifest 口径 4）：`--list` 7 臂 == stdout `Collecting` 7 == estimates 目录 7，三方一致后采数。
- 编译门：host `cargo +1.96.0 check -p udf-std-ext --features random --bench std_ext` ok；unix cfg 面 `--target x86_64-unknown-linux-gnu` 与 `--target aarch64-apple-darwin` 双 cross-check ok（symlink 臂类型检查面）。
- manifest roundtrip：`cargo +1.96.0 test -p udf-skeleton-infra --test manifest_roundtrip` 3 passed（stdext/fsx_paths 条目入账后）。
- rustfmt --check 本文件改动面 ok。

## unix 臂 CI 复验命令

```bash
# linux/macos runner（CI 平台矩阵；本机 Windows 无法出数）：
cargo +1.96.0 bench -p udf-std-ext --features random --bench std_ext -- fsx_paths symlink
# 臂存在性（--list 应含 fsx_paths/symlink_metadata_read，共 8 臂）：
cargo +1.96.0 bench -p udf-std-ext --features random --bench std_ext -- --list
```

## 后续

- 本目录为 `stdext/fsx_paths` 的首轮基线锚；OLD↔NEW 配对（若未来 fsx 面 source 变更）须新建预注册单引用本目录为 NEW/OLD 基线源。
- 归一深度梯度若进入评分面，按『适用维度表』补④并发⑤锁⑥内存水位⑦伪共享的 N/A/适用声明（本域单线程纯函数/单写者 IO，无锁无线程面）。
