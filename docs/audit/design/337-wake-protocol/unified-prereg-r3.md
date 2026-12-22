# 统一性能预注册修订版 r3 + 四臂统一对照骨架（#337 第三轮 · 自足版）

> **状态：FROZEN-PENDING**——纯设计/协议文本；零采数、零产品码改动。
> **版本**：r3 自足版（供粘贴 #337）。与本地孪生版正文逐字一致（本版仅头部不同、无本地路径附录）；本版不引用任何本地仓库路径，继承条款全部内联（§6.1），关键外部事实以来源名标注（std 文档 / rust-lang#52847 / Microsoft Learn / 本机 CIM 实测）。
> **任务书**：#337 第三轮设计任务书（审计 2026-12-22 03:42 评论）§五/§六/§七；节→条款映射见附录 A。
> **继承来源**：方案 2 单臂性能预注册（2026-12-22 冻结版，未采数）——统计条款已内联于 §6.1 并标注增量（§6.2 I1-I8）；该单原文不动。
> 修订规则：正式采集开始后本单不可变；修正/换臂 = 新建修订版引用本单。

## 0. 诚实纪律声明（文档序即决策序）

1. **先冻结 workload 与基线，后定界限**：§3（W 矩阵）、§4（负载维度）、§5（指标清单）先冻结；§7（非劣界限与预期方向）只引用已冻结量。文档节序 = 决策序，不存在「先选有利指标」通道。
2. **指标无增删豁免**：§5 = 任务书 §五「必须报告」九项逐项转录，每指标带测量方法；「只测 cancel microbenchmark」被 §5 九项全列 + §6.1-5 全指标非劣域双重堵死。
3. **W 矩阵七档全保留**：W=2048 带可行性注记（带数字）与预注册豁免条款；禁静默砍矩阵、禁以邻近档静默替代。
4. **FROZEN-PENDING 集中登记**：§11 登记簿列全全部待解锁项与解锁条件；正文以 FP-n 号引用。
5. **INCONCLUSIVE ≠ 无回归**：INCONCLUSIVE 不得宣称无回归；FEASIBILITY-BLOCKED 是环境事实，同样不得表述为无回归。
6. 本单为纯设计/协议文本，零采数、零产品码改动；全部正式读数在 §2 前门解锁前不得存在。

## 1. 四比较臂定义与「原型仪器」定位

### 1.1 臂定义（冻结）

| 臂 | 代号 | 内容 | 设计状态 | 实现 SHA |
|---|---|---|---|---|
| B | baseline 现有实现基线 | 共享 Condvar + 5 生产通知点锁纪律（现状行为，零产品改动） | 冻结（= cc27ef2 现状） | `cc27ef2`（== origin/main，2026-12-22 核验树净） |
| R | raw Wake Gate 原始 Wake Gate | 全局单 Wake Gate + generation（C1-C7 协议原样，未做第三轮 §三优化审查） | 冻结（#335 02:08 评论 + 协议细化文档） | FP-1 ⧗FROZEN-PENDING |
| O | optimized Wake Gate 优化 Wake Gate | 候选 Y：以 C1-C7 为正确性基线的优化审查产物（gate 粒度三档评估 / 短临界区 handshake / 通知合并 / 锁分片 / 快路径 + lost-wakeup 证明） | FP-2 ⧗FROZEN-PENDING（Y 设计单交付中） | FP-4 ⧗ |
| X | A+B+C | 候选 X：Global Epoch + Shared Wake Coordinator + Sharding + Demand-driven Wake（任务书 §二 C-1..C-9 全项必须正面解决） | FP-3 ⧗FROZEN-PENDING（X 设计单交付中） | FP-4 ⧗ |

角色定位：**B = 成本锚**（一切增量的零点）；**R = gate 结构成本参照**（回答「优化到底值多少」，非推荐候选）；**O/X = 对决候选**（任务书目标：优化到各自上限再比较）。

### 1.2 原型仪器定位声明（四臂同一声明）

- 本轮**禁采正式性能数据** ⇒ 本轮产出的一切 bench / 测量钩子 / 探针代码均为**测量仪器原型**，落点 = 采集门控区（`.gitignore` 面，不入库）。
- 原型仪器允许的运行 = **仪器自检**（判别力 / 等价性验证，PC 形态见 §6.4）：自检输出只回答「测量管线有没有判别力」，**禁止**作为候选优劣证据在任何文档、评论、报告中引用。
- **正式采数流程 = FROZEN-PENDING**（FP-8）：解锁条件 = §10 正确性 7 项（设计级）通过 + 维护者对候选设计的验收 + §2 采集前门全绿 + 对应臂实现 SHA 回填。解锁前不存在任何正式判定读数；一切「预期 / 先验」表述不构成读数。
- **四臂同形装置**：装置提交 H（bench + 测量钩子 + 解析器）在四臂树内容逐位一致（SHA256 比对入 manifest）；每臂唯一改动约束见 §1.3。

### 1.3 唯一改动约束（继承单臂版 P-07 口径，扩展四臂）

- B 臂：零产品改动 = `cc27ef2` + H。
- R/O/X 臂：`git diff <arm_sha> -- ':!<bench 路径>' ':!Cargo.toml'` 必须只含该候选设计改动（含其 rustdoc）；H 在四侧逐位一致。
- H 内容沿用继承单 P-07 形态：criterion bench 目标 + `wake-telemetry`（cfg 默认关，编译消除）+ F2/F4 环面；r3 扩展件见 §5 各指标行（全部走 H 或臂内补丁面，禁产品路径默认开钩）。

### 1.4 环境冻结（继承 P-09 内联）

- OS：Windows 10.0.26300 本机（配对消减频率漂移，不锁频）；本机实测基数（2026-12-22 CIM）：物理内存 31.9 GiB、commit limit 35.3 GiB；逻辑核数随 G7 探针一并记录。
- 工具链：`cargo +1.96.0` pinned 全程（stable 通道 ICE 遗症纪律）；target x86_64-pc-windows-msvc。
- 计时面 `--no-default-features`（std-ext 默认面零门）；log-embed 关（埋点宏消除，零 IO 污染）；bench profile（debug_assertions=false）。
- allocator：计时面 = 系统分配器；计量面 = CountingAllocator（分离，禁混采混报）。
- 配对只在单机同会话内有效；linux/macos 性能面归 CI perf 工作流（描述性，不参与本单判定）。

## 2. 采集前门（正式采数总闸，全绿前 FROZEN-PENDING）

| # | 门 | 继承/新增 |
|---|---|---|
| G1 | 四臂 SHA 回填完毕（B 已定；R/O/X 非占位符）；回填前禁采集 | 继承 P-06 扩展 |
| G2 | 各候选臂 diff 只含其设计改动；H 四侧逐位一致（SHA256） | 继承 P-07/P-08 |
| G3 | §10 正确性 7 项（设计级）全过 + 维护者验收；淘汰臂不得采数 | 新增（§七原则 1 兑付） |
| G4 | PC1-r3 判别力闸通过（首个解锁臂 REGRESSED + idle 子集 NO-CHANGE），先于一切主矩阵格 | 继承 §4 扩展（I6） |
| G5 | pilot 2 blocks 仪器稳定度：臂对 log-ratio MAD ≤ MDE_log/2；否则先修订本单 | 继承 P-13 |
| G6 | 补丁面等价验证（F4/P_state：臂内 ±MDE 带内；越出 = 该面弃用记 manifest） | 继承 F4 扩展 |
| G7 | W2048 探针数字回填 §3.1（或豁免条款启动记录入 manifest） | 新增（I8） |
| G8 | 通知点枚举复核：采集前树演进须重枚举五生产通知点 | 继承 P-10 口径 |
| G9 | 解析器真实输出验证（stdout+stderr 合看 + 条目数断言）；装置闸位置审计（全部断言在 criterion 闭包体内） | 继承坑预案 |
| G10 | 互斥脚本就绪（镜像按 cargo/rustc/link/cc 前缀判违规）；本单 SHA256 入 manifest | 继承 P-15 |

## 3. W 矩阵（冻结，七档全保留）

**W ∈ {1, 2, 8, 32, 128, 512, 2048}**，通知者线程固定 4 条跨臂不变（隔离 W 变量；继承单臂版口径）。

| W | 动机（一句） |
|---|---|
| 1 | 单 worker 纯序列化路径锚（notify 退化为定向） |
| 2 | 最小并发语义档（继承单臂版下界） |
| 8 | 常规生产形态；继承单臂版主判定档（延续性） |
| 32 | notify_all 放大可观测起点 |
| 128 | 中压竞争档（CP-D 生命周期面主档） |
| 512 | 高压竞争档（O 臂分片收益预期显影区） |
| 2048 | 压力上限档 + 可行性实证档（§3.1） |

### 3.1 W=2048 可行性注记（数字）

**结论（先验估算级，G7 探针后回填实测）：默认参数下可行。**

- 栈预留：std 线程默认栈 2 MiB（std::thread 文档：Tier-1 全平台现值）；2048 × 2 MiB = **4096 MiB = 4 GiB 地址空间预留**。
- 预留非提交：std 自 rust-lang#52847（2018 合入）起在 Windows `CreateThread` 传 `STACK_SIZE_PARAM_IS_A_RESERVATION` ⇒ dwStackSize 为 reserve，初始 commit 仅 1 页 + TEB/内核对象（Microsoft Learn 线程栈语义）。初始提交 ≈ 每线程数十 KiB ⇒ 2048 线程 ≈ **50-150 MiB 提交**；空闲 parked worker 物理页 lazy ⇒ 估计 **~200-400 MiB 物理**。
- 本机环境基数（2026-12-22 CIM 实测）：物理 **31.9 GiB**、commit limit **35.3 GiB**。最坏情形（每栈全深度触摸 ⇒ 4 GiB 全提交）headroom ≈ **8.8×**。
- **降杠杆（备选，非默认）**：`RUST_MIN_STACK` 对未显式指定 stack_size 的 spawn **替换默认值**（std lifecycle.rs：`env::var_os("RUST_MIN_STACK") … unwrap_or(DEFAULT_MIN_STACK_SIZE)`，进程内首次 spawn 后缓存）；scheduler worker 生成点（`Builder::new().name(…).spawn(…)`，std-ext scheduler.rs:287）无显式 stack_size ⇒ 杠杆可达 worker，**纯采集环境旋钮、零产品改动**。设 1 MiB ⇒ 预留降至 2 GiB。约束：**同 W 格四臂统一设置并记 manifest**，禁单臂专用；W≤512 格保持默认（格间可比），仅 2048 格允许。
- **G7 探针（采集前门，仪器自检范畴）**：隔离 target 内单进程 spawn 2048 线程 + 全体 park ≥60s，实测 commit / working set / 创建耗时 / 峰值 RSS，数字回填本节并记 manifest；任一指标超本节预估 3× ⇒ 启用降杠杆重探；仍不过 ⇒ 豁免条款。
- **豁免条款（预注册，禁静默砍）**：W=2048 若探针 + 降杠杆后仍不可行（OOM / 线程创建失败 / commit 超限），处置 = 该 W 格四臂全部标 **`FEASIBILITY-BLOCKED:<原因>`**，已采格照常判定，最终报告必含豁免节（原因 + 探针数字）；**禁止**以 W=1024 静默替代或删档。FEASIBILITY-BLOCKED 与 INCONCLUSIVE 语义互斥：前者 = 环境事实，后者 = 统计事实；两者均不得表述为「无回归」。
- 过载相态（D7）在 W=2048 的线程超订阅是**预期测量条件**（测公平性/backlog），非可行性失败。

## 4. 负载维度冻结（参数化；禁形容词定义）

**D1 cancel 速率形态**

| 档 | 参数化定义 | 聚合 cancel 速率（4 通知者） |
|---|---|---|
| D1-L 低频 | M3 构成（1 reg + 1 cancel/组）@ 10ms 组间隔 | ~400/s |
| D1-H 高频 | M1 构成（1 reg + 8 cancel/组）@ 1ms 组间隔 | ~32k/s |
| D1-B 突发 | M3 构成 @ 10ms 基线 + 每 100ms 注入突发窗：B=32 条 cancel 背靠背（取消窗内最旧 32 条），50 窗/相位 | 基线 ~400/s + 突发瞬时 320 条/窗 |

**D2 取消堆位**：D2-T 堆顶 = cancel 对象为堆根（最早 deadline）⇒ 强制 re-anchor 唤醒路径；D2-N 非堆顶 = cancel 对象 deadline=horizon（堆深 ≥ N₀/2）⇒ 墓碑路径。N₀=1024 预播池规模（跨格不变）。

**D3 op 混合**（构成即混合比；生命周期事件不摊销）：

| mix | 构成（每 op 组） | reclaim 压力（派生 FLOOR=16/RATIO=4） |
|---|---|---|
| M1 cancel-heavy | 1 register + 8 cancel（取消池内最旧） | ~每 2 组一次清扫资格 |
| M2 register-heavy | 8 register + 1 cancel（取消最旧控堆规模） | ~每 16 组 |
| M3 mixed-steady | 1 register + 1 cancel（池规模平稳） | ~每 16 组 |
| 生命周期 | stop：每实例拆除相位逐 worker drop；close：每实例 1 次 | 实例级统计，禁摊销进 per-op |

**D4 长 park**：周期档 1s + horizon 60s ⇒ 稳态 park 窗 ∈ [1s, 60s]（近纯 park）；采集面 = CP-F 1s 档 + idle 面。

**D5 worker churn**：稳态相位内每 2s 停 1 启 1（轮转，25% W 每 4s 换血）；测 churn 窗内 cancel p99 / register 延迟膨胀；采集面 = CP-D。

**D6 shard rebalance**（仅含分片的臂适用；B/R 臂记 **N/A-STRUCT「结构上不存在」**，非「未测」）：初始 S₀=4；触发 = 两 shard 负载比 ≥2:1 持续 3 个采样窗；测 rebalance 事件时长、迁移窗内 cancel p99 膨胀、迁移完成度（零滞留）。⧗FP-5：触发/迁移具体语义以候选设计文档为准，设计交付后采集前校准入 manifest；本单先冻结「测什么」。

**D7 相位四态**：

| 相态 | 参数 | 测什么 |
|---|---|---|
| 空闲 idle | 预播后零 op，10s 观察窗 | idle CPU / 虚假唤醒 |
| 稳定 steady | 提供速率 = mix @ 周期档（标称容量约 50%） | 主判定相位（CP-A/B/C/F） |
| 过载 overload | 提供速率 = 4× steady（组间隔 10ms→2.5ms），持续 5s/实例 | backlog / 公平性 / 最大传播延迟（CP-E） |
| shutdown | close() 含在途任务与 parked workers，drain 预算 5s | drain 时间 / 滞留资源（CP-E / CP-D 拆除） |

**D8 周期档**：100µs / 10ms / 1s（语义同继承单臂版：fire-churn 主导 / 常规 / 稀疏点火）；主判定档 = 10ms，100µs/1s 归 CP-F。

## 5. 指标清单冻结与测量方法（任务书 §五「必须报告」九项逐项）

采集面记号：F1 = 计时面（criterion 闭包直调公共 API，black_box）；F2 = fire-punctuality 池；F2r = 传播事件环（r3 新增）；F3 = 外部 OS 采集（按线程名）；F4 = 通知路径补丁面；FA = 计量面（CountingAllocator）；AUD = 关停审计读数。

| # | 指标（任务书原文要旨） | 测量方法（计数器 / 采样点） | 面 | 适用臂 |
|---|---|---|---|---|
| M1 | cancel 同步路径 P50/P95/P99/max | F1：criterion 闭包内直调 `cancel()` 计时至返回；分位取 criterion samples；session.json 参数双侧一致性校验（不一致 = pair 无效） | F1 | 四臂 |
| M2 | 完整通知传播 P50/P95/P99/max | F2r：通知发布点 t0 写预分配环（SeqCst store，seq 索引）；worker park 退出 + 复检完成写 t_perceive；离线 join 出事件级 (max t_perceive − t0) 分布；环预分配零稳态分配，写成本 ~ns ≪ MDE（10ms 档 5% = 500µs，冗余 4 个数量级以上，论证入 manifest） | F2r | 四臂（B 臂通知面 = 锁纪律 notify，同构环测锁释放 → worker 复检完成） |
| M3 | 最后受影响 worker 感知失效延迟 | F2r 同环：per-event 取 max over 受影响集 t_perceive − t0 ⇒ 事件级 max 分布；受影响集 = 事件所涉任务的注册 worker 域（D2-T ⇒ 全 W re-anchor 域；D2-N ⇒ 墓碑域 owner）；集成员由装置按 generation/epoch 采样侧写，不进产品路径 | F2r | 四臂（受影响集语义按臂：B = 锁纪律唤醒域；R/O = gate 全员；X = epoch 域 ∩ coordinator 传播域） |
| M4 | 任务实际恢复 / 执行延迟 | F2：`t_actual_fire − deadline`（µs u64 池按 seq 索引，回调内 1 次 store，相位后批量读）；恢复语义 = 突发窗（D1-B）后 3 个周期窗的 fire 迟到分布切片 | F2 | 四臂 |
| M5 | Scheduler throughput | 稳态相位完成 op 组数 / 墙钟；criterion 吞吐与相位账目双源比对，不一致 = pair 无效（装置闸） | F1 | 四臂 |
| M6a | CPU | F3 外部按线程名分类（worker/notifier/driver）采样 % Processor Time（Windows Get-Counter/typeperf；linux /proc/&lt;tid&gt;/stat）；窗前进程级 CPU 快照哨（窗外负载异常 = pair 作废） | F3 | 四臂 |
| M6b | context switch | Windows `Get-Counter '\Thread(*)\Context Switches/sec'` 按线程名过滤；linux /proc ctxt；macos 降级描述性。判定面 = Windows 主平台，跨平台读数仅描述 | F3 | 四臂 |
| M6c | syscall | 首选 ETW syscall provider（wpr/xperf 5s 窗）；linux strace -c；**降级代理**（无 ETW 权限）：进程内 park/unpark 与锁出入计数对，标注「代理计数非 syscall 绝对值」；两形态禁混报 | F3+代理 | 四臂 |
| M6d | allocation | FA：CountingAllocator 稳态 allocs/op；四臂金丝雀比对（逐位差 ⇒ 隔离失败整批作废）；**禁与计时面混采** | FA | 四臂 |
| M6e | 峰值内存 | 进程 PeakWorkingSet/commit peak 每实例记录（Get-Process/CIM）+ FA high-water；判读 = 描述性 + §3.1 可行性复核输入 | F3+FA | 四臂 |
| M7a | gate/coordinator 队列等待 | F4 补丁面：R/O = wake_all 入口 → gate 获得时刻差 + driver 侧 wait 前后差；X = coordinator 入队 → 出队等待（含 shard 分解）；B = **N/A-STRUCT**（无 gate/coordinator）；补丁需臂内等价验证（G6） | F4 | R/O/X |
| M7b | 最大 backlog + 公平性 | X：coordinator/shard 队列 high-water（原子 max）；O：通知合并层队列（若有）同形态；B/R 代理 = live_registrations 高水位 + M7c 等待分布（无通知队列结构）；公平性 = F2r per-worker wake 计数分布（max/min 比），过载相位评估 | F4+F2r | 四臂（队列结构仅 O/X） |
| M7c | 锁竞争 | 统一定义「通知路径互斥等待」：B = 状态互斥锁等待、R/O = gate 锁、X = coordinator/shard 锁；patch 面同构（临界区前后 Instant 对）⇒ 等待 p99/max + 持锁时长；Windows 外部佐证 = contention ETW（可选描述性） | F4 同构 | 四臂 |
| M7d | cache-line contention | 纯 std/Windows 无 stable 硬件计数通路 ⇒ **代理指标冻结**：(i) M7c 等待 p99 随 W 斜率（bouncing 推断）；(ii) gate/shard 布局静态审查 + 臂内布局对照；标注「代理非硬件计数」，仅描述性、**不进非劣判定域** | F4+静态 | 四臂 |
| M8a | idle CPU | F3 空载 10s 窗，每 worker CPU ms/s | F3 | 四臂 |
| M8b | 虚假唤醒 | 进程内计数：park 返回后复检条件未变 ⇒ spurious++（语义按臂：R/O = generation 未变；X = epoch 未变；B = Condvar 超时/虚假返回按 wait 后状态复检计数）；每轮 1 次 read+compare，成本论证同 F2r | 装置计数 | 四臂 |
| M8c | 唤醒放大 | ΔΣworker_passes / ΔΣnotify 事件（worker_passes 公共计数器锁外读；notify 事件数闭式）；X 臂双口径都报：合并前入队数与合并后传播数 ⇒ 分解 coalescing 率 × 每 wake 成本 | 装置计数 | 四臂 |
| M9a | shutdown drain 时间 | t(close() 调用) → t(全 worker join + close 返回) 墙钟，实例级；每格 12 blocks × 8 实例/臂 ⇒ 96 实例/臂/格，报实例中位与 max；超 drain 预算 5s ⇒ 记截断值 + 滞留 | 装置计时 | 四臂 |
| M9b | 最坏滞留资源 | close 返回后 AUD：live_registrations / heap_len / 未回收 tombstone 账目 / 未 drop 信标；跨实例取最坏；滞留 > 0 = 装置闸红（移交正确性门） | AUD | 四臂 |

## 6. 统计纪律（继承条款内联 + r3 增量标注）

### 6.1 继承条款（原样内联；出处 = 冻结单臂预注册 §2/§3.4/P-13..P-16）

1. **符号**：延迟类 log(后臂/前臂)、吞吐类 log(前臂/后臂)，>0 = 后臂劣化；MDE_log = ln(1.05) = **0.04879**。
2. **配对规模**：每比较格 ≥12 有效配对（r3 兑付口径见 6.2-I1）；序贯方案**禁用**；替换不追加（被替样本留 `*.discarded/`，禁读数满意补跑）；同格补跑 >2 次 ⇒ 该格 INCONCLUSIVE。
3. **报告统计量**：paired median、IQR、MAD、95% bootstrap CI（≥10,000 次有放回，percentile 法，**种子 = 20261222 预注册固定**）、逐臂 p50/p95/p99/max、吞吐、放大系数。
4. **判定**：CI 跨 0 或 |median| < MDE_log ⇒ INCONCLUSIVE；**>15% 回退规则**独立触发（>ln(1.15)=0.1398）⇒ 归因复测，归因不出 = INCONCLUSIVE。
5. **非劣判定域**：每格**全部**主判定指标须 NO-CHANGE-CONFIRMED 方可非劣；任一 REGRESSED/INCONCLUSIVE ⇒ 该格不过；**禁逐指标 cherry-pick**。
6. **漂移哨兵**：同格内臂间墙钟时长漂移 >15% ⇒ 该格 INCONCLUSIVE；idle 面另设窗外负载哨。
7. **同会话硬约束**：配对读数必须同会话（r3：同 block 四臂同会话）；跨格/跨族会话可不同。
8. **INCONCLUSIVE 处置**：该格不计入该候选「性能胜出」证据；后续修订必须新依据（更多 blocks / 更宽 MDE / 装置修正）= 新修订版，禁同装置同参数重试；**INCONCLUSIVE 不得宣称无回归**。
9. **计量/计时分离**：FA 面与计时面禁混采；allocs 金丝雀不等 ⇒ 隔离失败整批作废重采。
10. **MDE 前置 pilot**（G5）：正式采集前 2 个不计判定 pilot blocks；臂对 log-ratio MAD > MDE_log/2 ⇒ 功效不足，采集前修订（blocks 升 20 或 MDE 上调 + 依据）。

### 6.2 r3 增量（I1-I8，相对继承单臂版）

| # | 增量 | 内容 |
|---|---|---|
| I1 | 双臂 AB/BA → 四臂块旋转 | 1 block = 同会话四臂按旋转序各跑一次（序表：block index mod 4 循环移位）；每臂占每个序位 3/12 次；每格每臂对 12 组同会话配对、顺序 6/6 平衡 ⇒ 兑付「≥12 组有效 AB/BA 配对」 |
| I2 | W 扩档 | workers {2,4,8} → 七档 {1,2,8,32,128,512,2048} |
| I3 | 新负载维 | D1-B 突发 / D4 长 park / D5 churn / D6 rebalance / D7 过载相态 |
| I4 | 新指标 | M2 传播环 / M3 受影响集 / M7b backlog / M7d 代理 / M8b 虚假唤醒计数 / M9b 滞留审计 |
| I5 | F4 扩展 | gate-wait 补丁面 → R/O gate 形态 + X coordinator 形态 + B 状态锁同构（M7c）；等价验证扩展至各臂 |
| I6 | PC 扩展 | 阳性对照从单臂 → 各臂首个解锁时逐一证判别力（§6.4） |
| I7 | 比较族重编号 | C1-C13 → CP-A..F（格 × blocks，见 6.3） |
| I8 | 可行性门 | W2048 探针 + 豁免条款 + FEASIBILITY-BLOCKED 语义（§3.1） |

### 6.3 比较族（冻结；每格 12 blocks）

| 族 | 格构成 | blocks | 主判定指标 |
|---|---|---|---|
| CP-A 缩放主面 | M3@10ms × W 七档 × D2-N × steady | 84 | M1 p50/p99、M5、M8c |
| CP-B cancel 形态面 | D1{L,H,B} × W{8,128,2048} × 10ms × D2-N | 108 | M2 p99、M3 p99、M4 p99 |
| CP-C 堆位面 | D2{T,N} × D1-B × W{8,128,2048} × 10ms | 72 | M2/M3 路径分解（re-anchor vs tombstone）、M4 post-burst |
| CP-D 生命周期面 | W{128} × {D5-C on/off} × {D6-R on/off（分片臂适用）} + 拆除相位 | 48 | M9a stop/close p50（实例中位）、churn 窗 M1 p99、rebalance 时长 |
| CP-E 相位面 | idle W{8,128,2048}（F3 12 配对/格）；overload W{128,2048}；shutdown W{8,128,2048}（实例级 8/block） | 36+24+36 | M6a/M8a/M8b；M7b/公平性/M2 max（C-7 持续高负载最大传播延迟）；M9a/M9b |
| CP-F 周期档面 | D8{100µs,1s} × W{8,128,2048} × M3 | 72 | M4 p50/p99、M8c、M8a（1s 档） |

合计 ≈ **480 blocks**。格判读规则：无分片臂在 D6-R on 格记 N/A-STRUCT，该格判读仅对含分片臂有效。

### 6.4 判别力自检 PC1-r3 与 pilot

- **PC1-r3**：首个解锁臂（预期 R）注入阳性变异——通知路径注入 1ms sleep（变异补丁内容入 manifest）；预期：M1/M2/M4 类指标显著回退 ≫5%、CI 不跨 0 ⇒ REGRESSED；**同时 idle 子集须 NO-CHANGE**（空载无通知，验证计时面/账目面无串扰）。不能稳定判 REGRESSED ⇒ 管线无判别力 ⇒ 全部读数作废、修管线、本单重新冻结。后续臂（O/X）解锁时同法各证一次（注入点按其设计文档通知路径回填，FP-6）。
- **pilot（G5）**：2 blocks @ M3/W8/10ms 不计判定，只测臂对读数稳定度（MAD 门）。

### 6.5 信号语义总表（四臂版）

| 信号 | 语义 | 处置 |
|---|---|---|
| INCONCLUSIVE（CI 跨 0 / |median| < MDE） | 统计事实 | 该格不计入胜出证据；修订须新依据；**禁宣称无回归** |
| REGRESSED ≥MDE | 统计事实 | 该格非劣失败 |
| UNEXPECTED-CHANGE（显著改进） | 可疑信号 | 归因复测；归因不出 = INCONCLUSIVE |
| FEASIBILITY-BLOCKED | 环境事实 | 该格四臂标原因；禁静默替代；**禁宣称无回归** |
| N/A-STRUCT | 结构事实 | 记「该臂结构上不存在此通道」；不参与该格判定 |
| O(S)/Θ(W) 异步转移 | 复杂度标记 | 触发任务书 §七 决策原则 3/4 的表述标记；不改变统计判定，只约束表述 |

## 7. 非劣界限与预期方向（在 §3-§5 冻结之后定）

- **非劣定义**：某候选对某前臂在某格非劣 ⇔ 该格全部主判定指标 NO-CHANGE-CONFIRMED（CI ⊆ ±MDE 带）。界限参数（MDE_log=0.04879、周期档、W 格、mix 构成、blocks 数）**全部取自 §3-§5 已冻结量**——本节不含任何新的 workload 自由度。
- **基线冻结**：B 臂 = `cc27ef2`（2026-12-22 核验 == origin/main、树净）。
- **预期方向先验登记**（禁当结论）：
  - B vs R：预期**回退或等价**（gate 锁往返，继承口径）；显著改进 = UNEXPECTED-CHANGE ⇒ 归因复测。
  - R vs O：方向不设界（O 的目的即改变此关系），按非劣域判。
  - B vs X：M1 cancel 同步路径预期不劣于 B；M2/M3 传播路径成本**另账如实报告**——若 X 将 Θ(W) 转入异步传播（M2/M3 尾部恶化 ≥MDE），按 §8 原则 3 标记「Cancel latency 优化/关键路径转移」，禁称总成本 O(1)；标记不改变统计判定，只约束表述合规。
  - O vs X 与四臂总排序：**不预登记**（任务书：先把两者优化到各自上限）。
- 「先选有利指标」禁令兑付：§5 九项全列 + §6.1-5 全指标非劣域 + 预期方向仅结构先验（无有利性裁剪）。

## 8. 评判流程（任务书 §七 决策原则逐条转录）

```
Step 0 合同门：候选违反现行框架合同（#52 zero-locks 等）⇒ 必须随设计提交显式合同修订文本；
         禁暗中弱化。无修订文本且违合同 ⇒ 淘汰。                          （原则 2）
Step 1 正确性门：§10 七项全过方可继续；任一项 FAIL ⇒ 淘汰，不进性能投票。      （原则 1）
Step 2 记账门：§9 矩阵五行复杂度账（均/摊/最坏）完整提交；Θ(W)/O(S) 异步成本必须
         显式标记（原则 3/4）；笼统 O(1) 不接受。                          （§四记账格式）
Step 3 性能投票：Step 0-2 全过者进入 §6 统计协议判读（本单）；淘汰臂不采数不投票。（原则 5）
Step 4 排序输出：明确推荐排序 + 每个推荐依赖的前提；轮次内定位不变——方案 2 = 唯一主候选
         未获实施批准、方案 1 = 对照、方案 3 不作 lost-wakeup 修复。        （原则 6）
目标约束：本轮 = 把 O/X 优化到各自上限后用可复核证据选择；本单不预判胜负。     （原则 7）
```

逐条对照：原则 1 → Step 1；原则 2 → Step 0；原则 3 → Step 2 与 §6.5 标记行；原则 4 → Step 2；原则 5 → Step 3；原则 6 → Step 4；原则 7 → 目标约束。§四记账五行 = §9 行 1-5。

## 9. 四臂统一对照矩阵骨架（列头冻结；O/X 列 ⧗FP-6 待设计单回填）

| 记账行（冻结） | B = cc27ef2 | R = raw C1-C7 | O = 候选 Y | X = 候选 X | 判定/标记规则 |
|---|---|---|---|---|---|
| 1. Cancel synchronous path（原子/锁/扫描/分配/唤醒次数） | 现状行为（G8 重枚举时以代码审计行号回填要点） | 全局 gate 一次锁往返 + 全 W notify_all（协议 §6） | ⧗FP-6 | ⧗FP-6 | 均/摊/最坏三列必填；笼统 O(1) 不接受（原则 3 兜底） |
| 2. Notification propagation（coordinator/shard 数、队列操作、唤醒遍历） | N/A-STRUCT（无独立传播层） | 无独立层：notify_all 即传播 | ⧗FP-6 | ⧗FP-6 | O(S) 必须公开（原则 4） |
| 3. Worker park handshake（注册/二检/锁·原子） | 共享 Condvar wait + 状态复检 | gate 内相等性复检 + 原子放锁交接（协议 §7） | ⧗FP-6 | ⧗FP-6 | 快路径必须带内存序 + lost-wakeup 证明（§三 4） |
| 4. Anchor/index maintenance | 现行 re-anchor 路径 | 同 B（协议未改堆结构） | ⧗FP-6 | ⧗FP-6 | X 的 demand-driven 索引漏选分析必附（C-4） |
| 5. Shutdown/reclaim（等待/排空/回收/最坏滞留） | 现行 stop/close | 协议 §8 修订草案 | ⧗FP-6 | ⧗FP-6 | 最坏滞留资源边界必填（C-6/C-8） |
| 6. lost-wakeup 消除机制与证明锚点 | N/A（现状语义，残余窗已裁决） | C4 二检穷尽 | ⧗FP-6 | ⧗FP-6 | Coordinator 自身 lost-wakeup 单证（C-2） |
| 7. 生产通知入口覆盖（5 点 × waiter 入口） | 五点锁纪律 | 五点全过 gate（勘误后口径） | ⧗FP-6 | ⧗FP-6 | 漏点 = 淘汰（§六 3） |
| 8. gate/coordinator 数量与 W、S 关系；热点/竞争上界/false sharing | 共享 Condvar ×1 | gate ×1 全局 | ⧗FP-6 | ⧗FP-6 | 粒度三档评估（§三 1）；S 关系必填 |
| 9. 契约修订需求（#52/#109/rustdoc/ADR） | 无 | #52 修订 + #109 新增（草案） | ⧗FP-6 | ⧗FP-6 | Step 0 合同门 |
| 10. 依赖与 MSRV | 纯 std 现状 | std Condvar 无新依赖 | ⧗FP-6 | ⧗FP-6 | 新 OS 原语/第三方 = 显式契约变化（C-9） |
| 11. §六 7 项验收状态 | N/A（基线非候选） | 已冻结设计级自评 | ⧗FP-6 | ⧗FP-6 | → §10 骨架 |
| 12. Cancel-latency 标记适用性 | N/A | N/A（同步全 W） | ⧗FP-6 | ⧗FP-6 | 原则 3/4 触发即标记 |

R 列要点为已有冻结设计的引用摘要（#335 02:08 评论口径 + 协议细化文档），最终以该冻结文本为准；B 列要点在 G8 通知点重枚举时一并回填行号。

## 10. §六 正确性验收统一门（骨架；候选列 ⧗FP-6）

| # | 验收项（任务书 §六 原文要旨） | 候选 X | 候选 Y(O) | 统一判定规则 |
|---|---|---|---|---|
| 1 | 完整状态机与线性化点（register→…→unregister 全生命周期） | ⧗FP-6 | ⧗FP-6 | 任一项 FAIL/不完整 ⇒ 淘汰，不进性能投票（原则 1） |
| 2 | happens-before/内存序证明（含快路径） | ⧗FP-6 | ⧗FP-6 | 同上 |
| 3 | 生产通知入口覆盖矩阵 | ⧗FP-6 | ⧗FP-6 | 漏点 ⇒ 淘汰 |
| 4 | 确定性交错测试规格（含「最后检查—发布—park」窗口） | ⧗FP-6 | ⧗FP-6 | 覆盖 Coordinator 专属交错（C-2） |
| 5 | mutation 矩阵（删二检/改锁序/丢通知/重复通知/错误合并/迁移窗…必须红） | ⧗FP-6 | ⧗FP-6 | 任一必要变异存活 ⇒ 对应证明无效 |
| 6 | loom/等价穷举策略（依赖约束不允许时：替代证明 + 测试边界声明） | ⧗FP-6 | ⧗FP-6 | — |
| 7 | 平台原语证据 + 未验证项清单 | ⧗FP-6 | ⧗FP-6 | 清单非空不淘汰，但必须显式列（诚实纪律） |

R 臂（raw C1-C7）以已冻结协议文本为验收对照基准：O 臂验收必须显式声明「未弱化 C1-C7 任一必要同步步」并附 mutation 证据（§三 7）。

## 11. FROZEN-PENDING 登记簿（唯一待定项清单）

| # | 项 | owner | 解锁条件 |
|---|---|---|---|
| FP-1 | R 臂实现 SHA | 实现票（未派） | 设计已冻结；实现后过 §2 前门 |
| FP-2 | O 臂（候选 Y）设计文档 | Y 设计单（进行中） | 交付 + §10 验收 |
| FP-3 | X 臂（候选 X）设计文档 | X 设计单（进行中） | 交付 + §10 验收 |
| FP-4 | O/X 实现 SHA | 实现票 | 对应设计验收后 |
| FP-5 | D6 rebalance 参数细化 | X/Y 设计单回填 | 设计交付；采集前校准入 manifest |
| FP-6 | §9 O/X 列 + §10 候选列内容 | X/Y 设计单 | 设计交付 |
| FP-7 | 原型仪器代码（门控区） | 本轮/装置票 | 仪器自检可跑；正式采数仍锁（FP-8） |
| FP-8 | 正式采数解锁 | 维护者 | §2 前门全绿 + 设计验收 |
| FP-9 | §3.1 W2048 探针实测数字回填 | 装置票 | G7 探针运行 |
| FP-10 | 采数 scorecard 组号（继承 P-01 占位口径） | 实现票 | 实现票落定后回填 |

## 12. 预算（诚实估算，零读数）

- 采集：≈480 blocks × 4 臂 × 60-90s/臂稳态实例 ≈ **32-40h**（跨会话分族执行；block 内四臂同会话硬约束；族间可拆）。
- 构建：4 臂 × 计时/计量两配置冷构建 ≈ 4×2×6min ≈ 48min。
- 探针/pilot/PC1-r3/补丁等价验证 ≈ 2-3h。
- 面积说明：r3 ≈ 继承单臂版（8-10h）的 4-5 倍，源于四臂 × 七档 W × 新维度；任何削减必须走修订版并写明依据，禁静默砍。

## 13. 未验证清单

- 本单全部为设计/协议文本，零读数；「≈/~」均为先验论证非测量。
- R/O/X 实现形态未落码 ⇒ §9 复杂度账均为设计级先验。
- criterion 于 std-ext 的首次落地（H）未经编译验证（继承口径）。
- MDE 5% @ 12 blocks 功效未经 pilot 实证（G5 前置门）。
- Windows ETW syscall 采集通路未在本机验证权限（M6c 降级代理已备）。
- §3.1 W2048 数字 = 文档/源码佐证（std 文档、rust-lang#52847、Microsoft Learn、本机 CIM 实测基数）+ 估算；G7 探针未跑。
- 通知点枚举以采集时树态为准（G8）。

## 附录 A. 文档节 → 任务书条款映射

| 本单节 | 任务书条款（审计 2026-12-22 03:42 评论） |
|---|---|
| §1 四臂 + §1.2 原型仪器 | §五「比较现有实现基线、原始 Wake Gate、优化 Wake Gate、A+B+C」；本轮「禁采正式性能数据」约束 |
| §3 W 矩阵 | §五「W = 1、2、8、32、128、512、2048」 |
| §3.1 可行性注记 | §五 W 档完整性；诚实纪律（禁静默砍） |
| §4 D1-D8 | §五「低频/高频/突发 cancel；非堆顶与堆顶；register/cancel/reclaim/stop/close 混合；长 park、worker churn、shard rebalance；空闲、稳定负载、过载、shutdown」 |
| §5 M1-M9 | §五「必须报告」九项逐项 |
| §6 统计纪律 | §五「≥12 组有效 AB/BA 配对、MDE 5%、paired log-ratio + 95% CI；INCONCLUSIVE 不得宣称无回归」 |
| §7 界限与方向 | §五「先冻结真实 workload 和基线，再确定非劣界限；不能先选有利指标或只测 cancel microbenchmark」 |
| §8 评判流程 | §七「决策原则」七条逐条 |
| §9 对照矩阵骨架 | §七「统一对照」交付项 + §四「统一复杂度记账格式」五行 |
| §10 正确性门骨架 | §六「统一正确性验收」七项 |
| §11 FP 登记簿 | 本轮任务约束（禁改产品码/禁采数）+ 诚实纪律（FROZEN-PENDING 显式标注） |
