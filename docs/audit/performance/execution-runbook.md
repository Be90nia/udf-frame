# 执行手册：从预注册到报告（#276 Phase B 配对实验）

> 适用：`docs/audit/performance/preregistrations/` 下任何一张已固定、NEW SHA 已回填的预注册单。
> 前置读物：`preregistration-template.md`（字段/统计/artifact 契约）+ 指定预注册单本体。
> 环境事实：Windows + git-bash；机械盘（低 IO 纪律）；本机 stable 通道 ICE ⇒ **全程 `cargo +1.96.0`**。

## 步骤 0：输入校验（不做不开工）

1. 预注册单 P-01…P-16 无空项、NEW SHA 非占位符；采集前门清单全勾。
2. `git rev-parse <old-full-sha>` 与 `<new-full-sha>` 都能解析；`git diff --stat OLD NEW` 与「唯一目标改动」一致（有夹带 = 停，报单作者）。
3. 计算预注册单 SHA256（入 manifest.json 用）。

## 步骤 1：隔离 checkout/build（禁 worktree、禁主仓 checkout）

```bash
mkdir -p <实验根>/iso/{old,new}
git archive <old-full-sha> | tar -x -C <实验根>/iso/old
git archive <new-full-sha> | tar -x -C <实验根>/iso/new
```

- 双侧独立构建（互不共享增量产物）：
  ```bash
  cd <实验根>/iso/old && CARGO_TARGET_DIR=$PWD/target-bench \
    cargo +1.96.0 bench -p udf-skeleton-infra --no-default-features \
    --features <预注册单 P-09 feature 并集> --bench infra --no-run
  ```
- 取可执行文件路径：用 `cargo +1.96.0 bench … --no-run --message-format=json` 的 `executable` 字段（Python subprocess 读，**禁** git-bash `test -x` 反斜杠路径判断）；两侧各记一个 exe。
- 隔离副本的 bench 临时件落在 `<实验根>/iso/<side>/target-iso/`（代码用 `../../target-iso` 相对路径，随解包目录走），不污染主仓。

## 步骤 2：逐 pair 采集（AB/BA + 互斥检查 + 逐 run 产物隔离）

每 pair（共 N=预注册 pair 数）：

1. **互斥检查**：`tasklist | grep -iE "cargo|rustc|infra-|bench"` 只允许出现本轮自身进程；有残留 ⇒ 中止本轮、处理、以同 pair_id 补跑。pair 起止各一次，时间戳记入轮换日志。
2. **轮换**：奇 pair AB（OLD 先），偶 pair BA（NEW 先）。
3. **run**：直接调用 exe（不走 cargo 包装，避免不对称），传 criterion 参数与组过滤：
   ```bash
   CRITERION_HOME=<实验根>/raw/<pair_id>_<side> <exe> --bench \
     --sample-size <预注册值> --warm-up-time <预注册值> --measurement-time <预注册值> -- <组名过滤>
   ```
   （`CRITERION_HOME` 若被该 criterion 版本忽略，则改为：每 run 后**立即**整树拷贝 `target-bench/criterion/` 到 `<实验根>/raw/<pair_id>_<side>/` 再跑下一 run——二选一，reproduce.sh 写明实际用哪种。）
4. **有效性判定**：该组日志出现 `Analyzing` 且 `estimates.json` 存在才算有效 run；rc≠0 ⇒ 同 pair_id 补跑（替换不追加，`.discarded` 留档）。
5. **解析器断言**（manifest 口径 4 纪律）：脚手架解析的条目数 == `criterion --list`（或本 run 实际组数）自报数；不符 = 解析器版式错，修解析器，不硬跑。
6. 每 pair 完成即原子落盘轮换日志与已拷贝产物（tmp→replace），任何时刻中断都保有已完成 pair。

## 步骤 3：计量轮（C4 类比较）

- 计时 pair 全部完成后，按预注册单跑计量面（infra_allocs 形态或单内声明的等效面）：5 轮 OLD/NEW 交替（同 AB/BA 纪律），产出逐臂 `allocs_op / bytes_op / peak_retained_bytes` JSON。
- **计时/计量分离铁律**：计量面读数永不进延迟结论；延迟读数永不从计量面 target 取。
- 金丝雀核对：共有臂 OLD↔NEW allocs/op 逐位相等；不等 ⇒ 先查隔离（fixture 位置/feature/codegen），归因写入 analysis.md 再谈任何判定。

## 步骤 4：分析与判定

1. 从 `raw/` 读双侧 `estimates.json`（median/mean/mad）+ `sample.json`（逐 op 时间 ⇒ p50/p95/p99，仅 iter 臂），拼 `pairs.csv`（列定义见模板 §3.2；session_id 校验同会话）。
2. 统计脚本（预注册种子，percentile bootstrap ≥10,000 次）：逐比较算 paired median / IQR / MAD / 95% CI（log 空间），原始单位统计并排呈现。
3. 按模板 §2.3 出判定：INCONCLUSIVE / IMPROVED / REGRESSED / NO-CHANGE-CONFIRMED / UNEXPECTED-CHANGE；>15% 回退触发归因+复测流程；符号约定在 analysis.md 首行复述。
4. 判定只能改预注册单声明的证据状态；**分数变动归 PM**，执行代理不改 scorecard。

## 步骤 5：落盘

1. 组装 artifact 目录（模板 §3 树）：manifest.json（含预注册单哈希、P 字段原文、comparisons、verdicts）→ pairs.csv → accounting/ → analysis.md → reproduce.sh（把步骤 1–4 的实际命令固化进去）。
2. **最后一步**生成 SHA256SUMS（目录内其余全部文件；LF 行尾）。
3. 路径回执：报告里列出 artifact 目录全路径 + 预注册单路径 + 判定摘要。

## 步骤 6：移交

- 回执交派单方（PM 核对后走 issue 评论/账目流程）；执行代理不评论 issue、不关票（除非派单契约另有授权）。
- 复测请求（UNEXPECTED-CHANGE / >15% 回退）= 归因后**新建修订版预注册单**再跑，禁止就地改单。

## 常见坑（本仓实证，勿重踩）

- **机械盘 IO 臂单轮无判别力**（会话漂移 ±5~15%）⇒ IO 臂 pair 数必须取 20 档，禁 10 档。
- **组级 sample_size 会覆盖 CLI 参数**（或反之，随 criterion 版本）⇒ 以 run 后 session.json 实测值记 pairs.csv，两侧不一致 = 无效 pair。
- **CR 污染**：从命令替换里取 run id/SHA 时 `tr -d '\r\n'`，数值守卫后再用。
- **iter_batched 臂（cold-start 等）逐 op 分位数无效** ⇒ p50/p95/p99 留空并在 manifest 说明。
- **criterion 0.5.1 exe 直跑缺 `--bench` 静默退化 smoke 模式**（每臂单迭代、无统计、rc=0）⇒ 极易当「快跑成功」；判据=输出必有 `Benchmarking`/`Analyzing` 行且 estimates.json 落盘。另 `FILTER` 仅一个位置参数，双过滤=硬报错。
- **解包副本的 bench 临时件路径**：`../../target-iso` 相对 crate，落在各 iso 目录内；两侧 fixture 独立，禁共享 replay 夹具文件（夹具虽只读，共享会掩盖 NEW 侧 fixture 构建回归）。
- **禁止**：共享增量 target、跨会话拼 pair、peeking 后补跑、用 perf.yml 滚动读数当晋级证据。
