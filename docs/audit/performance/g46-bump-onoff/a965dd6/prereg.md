# Prereg 确认文档 — G46 AllocSite 真实 bump on/off 成本配对测量

执行票：#333（审计方预注册已发布，本文件为执行方确认 + 本机环境适配声明，不修改票面正典）。
冻结 SHA：执行时记录于 `artifacts/env.txt`（预期 a965dd62b46ba88b780476bc8ce8bfd250ca73b4）。
日期：2026-12-19。执行：Gap333（实现代理，零产品码改动）。

## 一、票面正典照抄（臂定义 / 并发形态 / 统计门禁 / 判读）

### 预注册臂（同一冻结 commit、同一构建产物，状态只在计时区间外切换）
1. **G-off**：global=false，site=true；测全局闸关闭的实际旁路成本。
2. **S-off**：global=true，site=false；测站点闸关闭成本。
3. **On**：global=true，site=true；完整生产启用路径（两级 load/branch + fetch_add）。
4. **RMW reference（诊断臂）**：独立 Relaxed AtomicU64 fetch_add；仅诊断，不作产品成本判定。

并发形态：
- t1 / t4 / t16。
- 单一共享 AllocSite（真 cache-line contention）。
- 每线程独立 AllocSite（分离计数行，无共享写热点对照）。
- 主判读分别报告 t1 启用增量（On−S-off、On−G-off）与共享/分离站点的并发扩展；RMW 不代替 On 臂。

配对与统计门禁：
- 同一冻结 commit 的状态臂配对（非 OLD↔NEW 代码对拍）；每 pair AB/BA 平衡交错。
- ≥12 组有效配对；主指标 ns/bump；次指标吞吐、p50/p95/p99（可稳定取得时）、alloc/op（预期 0）、t4/t16 scaling。
- MDE=5%；On 相对 S-off / G-off 增量分别算 paired log-ratio 与 95% CI；CI 跨 0 或判别力不足 = INCONCLUSIVE；不得只挑最快臂。

判读三则：
- 0.214 ns/bump 仅保留为 RMW 下界背景。
- t1 正增量稳定可测 → 按 t1 与 contention 分别报告；无稳定正读数 → INCONCLUSIVE（禁写零成本）。
- t1 有增量但共享站点额外放大 → 区分算法与 cache-line contention，禁直接建议 padding/sharding。

非目标（照抄）：不改 AllocSite API/原子序/开关语义/内存布局；不加 padding、分片、TLS、自动采样；不以纯 RMW 微基准替代真实 bump 路径。
（注：分离行对照所需的站点间隔离由**夹具侧**填充数组实现——AllocSite 本体 32 B 相邻必蹭行，夹具不垫片则「分离行」臂不成立；产品 AllocSite 布局零改动。）

## 二、本机环境适配声明（Windows / i9-9900K 8C16T）

- **调用边界与 profile**：独立 consumer bench crate（`consumer-bench/`，自带空 `[workspace]`，path 依赖指向 `../../../../skeleton-infra`），默认 release profile（opt-level 3，无 LTO）。依据：本仓 workspace 根**无 [profile] 段**（已核实），即仓内部署/bench 面同为默认 release；且票面要求的「独立 consumer crate」= 外部采用方默认构建 regime。`bump` 无 `#[inline]`、非泛型 ⇒ 无 LTO 下跨 crate 必为不透明 call（asm 复核确认后采数，见 §四）。
- **feature 面**：`default-features = false, features = ["memgov"]`（`alloc_site` 的最小门控面；default 经 pool 连带 memgov，等价可用）。
- **CPU 亲和（Windows 手段）**：`Start-Process` 启动被测 exe 后立即 `Get-Process` 赋 `ProcessorAffinity`（5.1/7 均无 `-ProcessorAffinity` 形参；赋值生效于进程创建后毫秒级，恒在 criterion 首个 warmup 之前 ⇒ 计时区间全程钉住）：t1 → 0x1（逻辑 0），t4 → 0xF（逻辑 0-3），t16 → 0xFFFF（全部 16 逻辑核）。SMT 粒度限制如实记录：掩码按逻辑处理器划分，t4 的 0-3 含 2 物理核的两个线程。无显式频率钉扎（Atlas 电源方案，见 env.txt）；漂移由配对差分与 CI 吸收，超宽按 INCONCLUSIVE 判。
- **每臂同迭代数**：criterion 自适应 iters 会随臂漂移，违反「每臂相同迭代数」——改为**固定批量**：f 忽略 criterion 传入 iters，每样本恒跑 FIXED_N 次总 bump（t1=4,000,000；t4=1,000,000；t16=400,000；同 config 内共享/分离/各臂同 N）。per-sample ns/bump = 样本耗时 ÷ FIXED_N（自算，criterion 聚合统计弃用——其 iters 与真实批量不符）。criterion 原始 samples.json.gz 照存为原始证据。
- **采样参数**：sample_size=50，warm_up_time=50ms（warmup 每次调用即全批量，1-2 次即达标），`--noplot`。
- **配对协议**：12 轮 × 6 config（t{1,4,16} × {shared,iso}）× 4 臂 = 288 次独立进程调用（criterion harness 单位置过滤器纪律：每次 `--bench <唯一id>` 逐臂采）。轮内序 AB/BA 平衡：偶轮 [On, S-off, G-off, RMW]，奇轮 [RMW, G-off, S-off, On]（On−S-off、On−G-off 两比对各得 6 AB + 6 BA）。
- **black_box/防折叠**：固定批量循环内为不透明 call（G-off 空环消除不成立——call 不可删除）；RMW 臂 RMW 自带副作用。无需逐迭代 black_box（无 LTO 下恒为 call，asm 复核为准）。
- **计时区间纪律**：线程 spawn 在计时外（barrier 集结后才起表），状态切换/复位在校验区间外；每臂同 exe 同构建产物。
- **判别力口径（MDE=5% 落地）**：per comparison/config，n=12，log-ratio 95% CI = mean ± t(0.975,11)=2.201 × SD/√12；CI 跨 0 → INCONCLUSIVE；CI 不跨 0 但相对半宽 >5% → 判方向成立但标「MDE 未达」。结果不挑最快臂，全臂报告。
- **判读遵循票面三则**；0.214 ns/bump 不作为本实验读数。

## 三、产物清单（本目录 gitignore 区）
- 本 prereg.md；consumer-bench/（bench crate 源）；run_pairs.ps1（复现脚本）；analyze.py
- logs/：每次调用的 stdout/stderr（criterion stderr 双流合看）
- raw/：round{01-12}/<id>/ 的 criterion 原生工件（samples.json.gz、estimates.json、benchmark.json）
- artifacts/：asm/（环内形态反汇编）、env.txt（CPU/OS/rustc/affinity/profile）、alloc_check.log
- pairs.csv、analysis.md、SHA256SUMS

## 四、采集管线先验（纪律绑定）
1. asm 先行：采数前 `--emit=asm` 核环内形态（每 bump 一条 call、无 LICM 提升/空环）。
2. criterion stdout+stderr 双流合看；每轮工件原子拷贝（tmp→move）；estimates/samples mtime 入 manifest 作陈旧校验。
3. 解析器用首轮真实输出验证条目数（样本数 == sample_size）后才放行全量跑。
