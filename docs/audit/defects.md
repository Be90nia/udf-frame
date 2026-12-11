# 缺陷 / 设计债台账（defects）

> 对应 GH issue #244 交付物 3。登记 #246–#253 八张专项 issue 的**全部 audit leads**，状态一律 `leads-unverified`：
> 本台账只登记不裁决——复现与确认归各专项票（issue 原文要求「Reproduce on current main」后方可动手）。
> gh↔bd 映射来自 `verify/2026-12-11-roadmap/gh-to-bd.tsv`。
> 列：severity / 可复现性 / 影响 / 根因 / owning issue / 依赖 / 验收证据（应补什么证据才算收口）。

| id | 来源组 | 摘要 | severity | 可复现性 | 影响 | 根因 | owning issue (gh / bd) | 依赖 | 验收证据（应补） | 状态 |
|---|---|---|---|---|---|---|---|---|---|---|
| D-246-1 | G37 journal | `open_with_limit()` 以 `set_len(complete_end)` 截断未终结尾部后，重新打开前无显式 `sync_all()` 屏障——恢复截断可能不持久即暴露可写句柄 | P0 | 待复现（崩溃窗口，需故障注入） | 崩溃恢复后账本可能回退到含已截断内容的状态；违反「恢复截断先持久再可写」预期 | 截断与可写发布之间缺持久化屏障 | gh-246 / udf-frame-p8mh | 无（P0 首票） | 截断→sync→reopen 故障注入矩阵全绿；平台差异（Windows/Unix）行为记录 | confirmed-fixed @ main（复现红 3F/4P→修复后 9 边界矩阵全绿；`journal.rs` 恢复事务 sync 屏障 + `tests/journal_recovery.rs` 9 测；`reports/2026-12-11-roadmap/246-fault-matrix.md`；unix 分支真平台归 CI） |
| D-246-2 | G37 journal | `create_with_limit()` 同步临时文件内容并以 `hard_link()` 发布，但父目录项持久性未显式同步 | P0 | 待复现（掉电窗口） | 发布后掉电可能丢目录项（文件内容在、名字没了） | 发布协议缺目录 sync 步骤（平台不支持时需显式弱保证） | gh-246 / udf-frame-p8mh | D-246-1（同属恢复事务重构） | 发布耐久策略按 OS 分别实现并测试；不支持目录 sync 的平台显式声明弱保证 | confirmed-fixed @ main（temp sync→hard_link→unix 父目录 sync+失败回收；mac/Win 弱保证显式直通 `sync_parent_dir`；顺带修 Windows `.tmp` 孤儿；同上矩阵报告；`#[cfg(all(unix, not(target_os = "macos")))]` 真平台归 CI） |
| D-247-1 | G38 view | 重复 BindingId 检测用 Vec 逐条线性搜索，最坏 O(N²) | P1 | 静态可证（代码形状）+ 大区域基准可复现 | 大区域/敌意分布下发布扫描二次方退化 | 检测策略未随条数规模选型 | gh-247 / udf-frame-oc5i | #245（替换前后需基准证明） | O(N) 策略落地 + 真实/敌意分布基准配对对比 | leads-unverified |
| D-247-2 | G38 view | TAG_BYTES 转换为 JSON `Value::Array` 对二进制载荷逐字节建 Value，分配与内存放大 | P1 | 静态可证 + 大载荷分配 profile 可复现 | 大二进制区域发布内存峰值失控风险 | 二进制载荷走 JSON 值面路径无零拷贝替代 | gh-247 / udf-frame-oc5i | 无 | 大载荷分配/峰值实测 + 阈值或二进制旁路设计（不静默改 schema） | leads-unverified |
| D-247-3 | G16/G38/G39 view | 跨语言 golden vectors 与差分测试缺失（TS 镜像读器在 docs/ 无共享字节夹具） | P1 | 不适用（覆盖缺口） | wire 兼容性声明无跨语言证据 | 参考解码器与夹具未建立 | gh-247 / udf-frame-oc5i | 无 | 各支持语言共享 golden fixtures + 差分测试通过；未 ship 的 binding 显式声明参考解码器 | leads-unverified |
| D-248-1 | G48 objpool | shard max/idle cap 按片分摊：一片拒收/降级时另一片可能仍有闲置配额 | P1 | 待复现（偏斜负载可构造） | 利用率下降、尾延迟上升；跨片配额不可用 | 静态配额切分无共享/转移机制 | gh-248 / udf-frame-wrbn | #245（偏斜基准） | 偏斜/均匀负载基准 + 配额方案选型（共享配额/动态转移/全局 permit）+ 无中心锁证明 | leads-unverified |
| D-248-2 | G44/G50 mempool/sizeclass | SizeClassPool per-class max 语义（每类 vs 全局总预算）歧义；MemoryPool 指标为快照非原子、resize 后在途 reservation 才完成（**已文档化语义，不得误改**） | P1 | 静态可证（命名/文档歧义） | 采用方对总预算误判；指标读数与直觉偏差 | 预算轴未显式分名 | gh-248 / udf-frame-wrbn | 无 | 预算轴显式命名与文档（alive/idle 字节/per-class/in-flight/快照一致性五轴分离）；可选全局预算带零成本 opt-out | leads-unverified |
| D-249-1 | G34 fx | FxScope 关闭序窗口：转入 Draining 与内部取消可能先于 accepting 关闭可观测——与文档化停机序冲突（评审路径内未使任务逃过最终 abort，但顺序语义不符） | P1 | 待复现（并发窗口，需 barrier/seam 确定性构造） | 停机序的可观测行为与文档不一致；close 线性化点不唯一 | close/cancel/abort 各转换点缺统一线性化定义 | gh-249 / udf-frame-pc89 | 无 | 确定性竞态测试（spawn×close 各转换点、双并发 shutdown、回调内重入）；状态机与线性化点文档 | leads-unverified |
| D-250-1 | G51/G52/G32 compose | 旧组合路径中子 EffectBuf 可能在父级决策前累积——深度有界但宽度相关内存风险（#235 相关历史；当前实现须重读，不得假定未变） | P1 | 待复现（宽度矩阵内存峰值） | 大 fanout 组合内存峰值失控；预算只有深度轴 | 子缓冲生命周期先于父级预算决策 | gh-250 / udf-frame-6d9c | 无 | 宽度/字节预算定义 + 溢出语义（拒/延/截断，禁静默丢）+ 内存峰值矩阵（深度×宽度） | leads-unverified |
| D-251-1 | G18 cache | 读路径 Hash/Eq 与 V::clone 仍在共享锁内执行（drop/insert 已移出；**已文档化限制**）；昂贵 trait 实现下锁持有时间失控 | P2 | 待复现（昂贵 Hash/Eq 注入基准） | 锁内用户代码 → 尾延迟/重入风险（契约要求不得在内部锁下调用户 trait，除非显式安全） | 锁内查表/克隆的固有形状，替代方案未证 | gh-251 / udf-frame-ghpi | #245（contention 基准） | reentrancy 测试 + 昂贵 trait contention 基准 + 方案选型（预计算/代际校验/Arc 存储外移）不弱化 LRU 线性化 | leads-unverified |
| D-251-2 | G29 scheduler | 取消墓碑保留上界与压实未验证：清理工作量可能随全寿命注册数意外增长 | P2 | 待复现（长寿命高频注册/取消） | 内存随寿命增长；清理退化为 O(总注册数) | 墓碑回收策略未证有界 | gh-251 / udf-frame-ghpi | 无 | 保留上界测试 + 压实摊还证据 | leads-unverified |
| D-251-3 | G29 scheduler | timer 漂移/missed-wake/停机重启语义未验证；确定性 tick 路径与生产 worker 的独立性需复核 | P2 | 待复现（fake-clock 可确定性构造） | 漏触发/漂移不可诊断；重启后行为未定义 | 边界语义未逐项验证 | gh-251 / udf-frame-ghpi | 无 | fake-clock 确定性边界测试（漂移/missed wake/shutdown-restart） | leads-unverified |
| D-251-4 | G17/G28 backoff/retry | attempt 计数/总时长预算/jitter 上界/溢出饱和/取消与 async sleep 未逐项验证；deadline 后不得重试、非幂等操作禁隐式重试未显式化 | P2 | 待复现（fake-clock + 饱和输入） | 超预算重试、非幂等副作用重复 | 边界语义未逐项验证 | gh-251 / udf-frame-ghpi | 无 | fake-clock/deterministic-random 测试：deadline 后零重试、attempts 上界、jitter 上界、溢出饱和 | leads-unverified |
| D-251-5 | G27 ratelimit | 并发 refill/consume 记账、时钟回拨、大时长、浮点边界与饱和未验证；公平性未表述（不得暗示 FIFO） | P2 | 待复现（并发+时钟注入） | 记账漂移；等待者顺序误判 | 时间与记账边界未逐项验证 | gh-251 / udf-frame-ghpi | 无 | 并发 refill/consume 压测 + 时钟回拨/浮点边界测试；公平性契约显式化 | leads-unverified |
| D-252-1 | G54/G09 config | 程序化 `.layer(Value)` 可绕过嵌套深度治理 → 深值栈溢出/abort | P1 | 待复现（深嵌套 programmatic layer） | 恶意/意外深值致进程崩溃（abort 不可恢复） | 深度治理只覆盖文件面，programmatic 面旁路 | gh-252 / udf-frame-vjr8 | 无 | 文件+programmatic 两面一致的最大深度限制 + 迭代式校验/合并证据 | leads-unverified |
| D-252-2 | G21 fsx | symlink 遍历/TOCTOU 边界：实现为「路径检查后 open」，不得宣称无竞态沙箱；平台差异（大小写折叠等）未显式化威胁模型 | P1 | 待复现（替换竞态，需构造） | 沙箱声明与实现不符 → 越权访问风险 | 威胁模型未显式化；未用目录句柄相对 API | gh-252 / udf-frame-vjr8 | 无 | 威胁模型文档 + symlink loop/替换竞态/权限变化/Windows 行为测试；或改用句柄相对 API | leads-unverified |
| D-252-3 | G40 logx | 脱敏对结构化字段/嵌套值/交替格式/错误链的覆盖未验证（正向+负向测试缺） | P1 | 待复现（嵌套秘密注入） | 秘密经嵌套结构泄漏 | 脱敏面覆盖矩阵未建立 | gh-252 / udf-frame-vjr8 | 无 | 结构化/嵌套/错误链脱敏正负测试全绿 | leads-unverified |
| D-252-4 | G40/G41 logx | 队列/保留/待投递上界与溢出可观测性未验证；buffered/flush/sync 耐久词未澄清 | P2 | 待复现（饱和投递） | 溢出静默丢失或无限堆积；耐久声明含糊 | 上界与溢出面未逐项验证 | gh-252 / udf-frame-vjr8 | 无 | 各队列/retention 上界测试 + 溢出可观测证据 + 耐久词文档化 | leads-unverified |
| D-252-5 | G41 logx | sink panic/失败路径可能递归触发同一失败 sink（failure reporting 递归风险） | P2 | 待复现（注入失败 sink） | 失败报告自身死循环/死锁 | 失败上报通道无递归屏障证据 | gh-252 / udf-frame-vjr8 | 无 | 失败 sink 注入测试：无死锁、无无限递归 | leads-unverified |
| D-252-6 | G41 logx | disabled 路径开销与 enabled 路径分配未基准化 | P2 | 不适用（测量缺口） | 关日志时热路径隐性开销不可证 | 无基准 | gh-252 / udf-frame-vjr8 | #245 | disabled/enabled 两路基准 + 分配计数 | leads-unverified |
| D-253-1 | 全局 | 公开面 semver/API diff 机制缺失：无 rustdoc JSON 基线比对门（本 inventory 为首个快照，静态手工维护） | P1 | 不适用（机制缺口） | 破坏性变更可能静默进入 | 无 CI 门 | gh-253 / udf-frame-8ktk | #244（本清单为基线） | CI 集成 cargo-semver-checks（或等效 rustdoc JSON diff）对基线跑通 | leads-unverified |
| D-253-2 | 全局 | 默认依赖树与 README 承诺未系统验证；optional feature 泄漏（默认树进三方依赖）未逐 feature 验证 | P1 | 不适用（验证缺口） | 「默认零三方」承诺失效风险 | cargo tree 证明未固化为门 | gh-253 / udf-frame-8ktk | 无 | `cargo tree` 三 crate 默认树快照测试（反例：开 optional feature 后子树进树） | leads-unverified |
| D-253-3 | 全局 | 外部采用方编译夹具未入库（verify/consumer-sim 为一次性夹具区，gitignored）：workspace 外视角的编译验证不在门内 | P2 | 不适用（覆盖缺口） | 采用方视角编译错误（E0423/E0004/E0277 类）逃过门 | 夹具一次性、不入库 | gh-253 / udf-frame-8ktk | 无 | 入库的 compile-only consumer fixtures（含反例）纳入 CI | leads-unverified |
| D-253-4 | G01–G16 skeleton | trait 契约文档完备性未逐项核验（cancellation/blocking/ownership/reentrancy/ordering/error/durability 八项逐 trait 核对未做） | P2 | 不适用（审计缺口） | 隐性契约（未写明的限制）风险 | 未逐项核对 | gh-253 / udf-frame-8ktk | #244（清单为底稿） | 逐 trait 八项契约核对表 + 缺口补文档 | leads-unverified |
| D-253-5 | 全局 | MSRV/target 矩阵验证面窄：rust-version=1.87 已声明、CI 三平台有 msrv job，但受支持 target 清单未显式声明并测试 | P2 | 不适用（验证缺口） | 声明外 target 编译失败无门 | target 矩阵未文档化 | gh-253 / udf-frame-8ktk | 无 | 受支持 target 显式清单 + 最小矩阵 CI | leads-unverified |

## 登记纪律

- 本台账**不裁决**：`leads-unverified` = 登记自 issue 原文的审计线索，未经当前 main 复现确认。
- 各专项票收口时：复现确认 → 改状态（confirmed-bug / contract-gap / perf-concern / design-tradeoff / validation-gap）→ 附验收证据与 commit/run 链接。
- 已文档化取舍（如 D-248-2 的快照指标、D-251-1 的锁内读路径）仍登记在案：状态不为缺陷，但改分/改码前须按 issue 口径显式评审。
