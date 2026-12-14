# 54 组 × 七维缺口索引（GH #267 前置测绘）

> 用途：GH #267（[UDF 10/10][Phase 4] 七维证据闭环）的前置只读测绘——逐格列出 <10 位点的缺口、修复任务形态、工作量与优先级。
> 权威分：`scorecard.md` **终审改分表**（2026-12-12，19 组）+ PM 已落四处修注（`phase2/final-review.md` §7 #1–#4：G42 Test 6→8 / Perf 3→5、G08 注记修正、G16 注记修正、汇总句下界修正）。基线表保留历史，不作为有效分。
> 范围：Corr / Conc / Res / API / Obs / Test / Docs 七维 × 54 组 = **378 格**。Perf 维 54 格归 #266（含 D-259-perf-batch 的 std-ext 13 组），本表不重复。
> 现状：终审后分布 Corr 7–9 / Conc 7–8 / Res 6–8 / API 7–8 / Obs 6–8 / Test 6–9 / Doc 7–8——**没有任何格 = 10**，故本表覆盖全部 378 格。
> 方法：只读。输入 = scorecard（终审表）+ defects.md + trait-contract-audit.md（#255，32 trait×8 格 gap=0）+ 四份 phase2 审计记录（G01-G16 / G17-G29 / G30-G42 / G43-G54-tail）+ final-review.md + #271 裁决（`cache-lockout-design.md`）+ 变异报告（`mutation/report-2026-12-13.md`）。缺口描述以四份 phase2 记录的「现分→目标分」表与 validation-gap 台账为源，未重读源码（如右上取证据请按各格所引锚复核）。
> 边界：本文件为唯一可写产物；不改 scorecard/defects/代码；禁 commit/push。

## 0. 口径

**优先级**（对齐 issue #267「优先次序」五档）：

| 级 | 定义 | 对应格数 |
|---|---|---|
| **P1** | 次序 1 最低分位点：Test=6 的 G03/G09/G12/G22/G36/G45 六格 + Res=6 的 G18 一格（已有 #271 裁决上下文） | 7 |
| **P2** | 次序 2 并发/生命周期关键域：Fx(G34)、ThreadPool(G47)、Scheduler(G29)、Cache(G18)、Notify(G13)、Journal(G37)、Shutdown(G53) 的 Conc/Corr/Res/Test/Obs 承重格 | ≈32 |
| **P3** | 次序 3 公开契约层：skeleton 20 个公开 trait（G01–G16）及其实现边界的 API/Doc 格 | ≈30 |
| **P4** | 次序 4 跨 feature / OS / runtime / MSRV / consumer-sim 面 | ≈18 |
| **P5** | 其余（含次序 5 独立终审复核面） | ≈291 |

**任务形态词表**：测试 / 文档 / 模型验证（loom、模型对拍、状态机推演可执行化）/ 原型 / 契约裁决（含 N/A 理由成文、分值复认评审、取舍拍板）。
**工作量**：S=半天内、M=1–2 天、L=≥3 天（单人；并行代理可压缩墙钟）。

**共因编码**（逐格行内引用，避免重复；均为升 10 的共性缺口）：

| 编码 | 共因 | 形态 |
|---|---|---|
| ①变异 | Test 10 门槛=「G01–G54 mutation target map 全覆盖 + survivor 全裁决」。现状：9 变异仅覆盖 journal/fx/cache/scheduler 四状态机（`docs/audit/mutation/`），survivor kill-patch PR **#263/#264/#265 全 OPEN 未并**（补测不在 main，runner 用 patch 快照验证） | 测试+契约裁决 |
| ②NA清单 | Doc：各域「不适用项显式清单」（平台差异/并发语义/流式面 N/A 声明句）+ 消费者侧外部 crate 示例缺；「本地留存未入库」锚需换入库数据或删引用 | 文档 |
| ③反例 | API：组级 consumer-sim/compile_fail 反例面（misuse、重复注册、关闭后调用、跨 runtime）缺——CI consumer-sim/semver 门是全局面，组级反例未逐一落 | 测试 |
| ④锚 | Res：零分配/上界承诺缺仓内 alloc 锚测试或峰值实测锚（先例 `paths_alloc.rs`/`fields_alloc.rs`） | 测试 |
| ⑤观测 | Obs：失败路径可观测结果未逐一定义；「无事件」纯函数域缺架构/契约理由成文；事件-结果一致性测试面缺 | 文档/测试 |
| ⑥属性 | Corr/Test：property/随机化属性面缺（现多为定向单测；fuzz 为固定种子单测形） | 测试 |
| ⑦交错 | Conc：确定性交错矩阵缺（barrier/waker/会合 seam；禁 sleep 猜竞态——issue B 节硬要求） | 测试 |
| ⑧注入 | Corr/Res：故障注入矩阵化缺（磁盘满/权限突变/中途失败/饱和路径现散落或仅有声明） | 测试 |
| ⑨复认 | 分值复认：证据已落地（#257/#258/#259 批）而 scorecard 分值未随升——按 issue 原则「证据落地+独立评审后方可上调」，升分动作=独立评审裁决，不是新工程 | 契约裁决 |

---

## 1. 逐组缺口表（G01–G54）

格式：`维度 | 现分 | 缺口（缺失证据） | 形态 | 量 | 优先`。

### G01 核心状态契约（skeleton）— Corr7 Conc7 Res7 API8 Obs6 Test7 Doc8
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 7 | 确定性/纯函数契约已成文；「故障路径专项矩阵」在实现侧计分（G32 面）；10 另需 reducer 纯度的类型级/模型级证明（新能力，issue#136 现为纪律） | 模型验证 | L | P3 |
| Conc | 7 | 「界不对称」（根 Send+Sync/解释器 Send）已成文；契约层无自有并发原语——10 需装配面并发语义模型验证 | 模型验证 | M | P5 |
| Res | 7 | 深度预算/拒绝语义成文（Store ①）；守恒式边界测试归实现组（条数界在 G02 计） | 文档 | S | P5 |
| API | 8 | E0277 分片作根拒绝+consumer-sim 夹具在 CI；缺组级反例面扩充（③） | 测试 | S | P3 |
| Obs | 6 | 纯函数无事件面=结构性 N/A；缺「无事件契约」显式架构理由成文（⑤） | 契约裁决 | S | P5 |
| Test | 7 | toy 环 doctest+infra 消费面密集；10 需变异覆盖（①） | 测试 | M | P5 |
| Doc | 8 | rustdoc 极完备（trait 审计 gap=0）；缺 N/A 清单（②） | 文档 | S | P3 |

### G02 效果词表（skeleton）— Corr8 Conc7 Res7 API8 Obs7 Test8 Doc8
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | cap/lease/size_hint 全钉死；缺 push_batch 谎报双向 property（⑥）+EffectKind::of 演进陷阱守护测试 | 测试 | M | P5 |
| Conc | 7 | `&mut` 单写者成文；iter/overflowed 并发读面语义未声明验证 | 文档 | S | P5 |
| Res | 7 | 条数界+RAII 成文；「字节界≠条数界」缺量化锚（④） | 测试 | S | P5 |
| API | 8 | 受控构造+non_exhaustive+const fn 校验；StagingLease/SinkLease 双形并存的长期取舍未拍板（动 API 需 semver 评审前置） | 契约裁决 | M | P3 |
| Obs | 7 | overflowed/remaining_limit 读侧成面；撞车读侧归实现方已文档化；缺读侧一致性测试+NA 理由（⑤） | 测试 | S | P5 |
| Test | 8 | 三面密集含判别力注释；10 需变异（①） | 测试 | M | P5 |
| Doc | 8 | 演进纪律成文；缺 N/A 清单（②） | 文档 | S | P3 |

### G03 效果解释（skeleton）— Corr7 Conc7 Res6 API7 Obs6 Test6 Doc7
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 7 | panic=at-most-once/外部 indeterminate 语义成文；缺判别测试（实现侧 G32/G34 面）与端口兑现证明链（⑧） | 测试 | M | P5 |
| Conc | 7 | 排空环独占成文；并发测试全在实现侧——缺归属声明+引用链 | 文档 | S | P5 |
| Res | 6 | 回灌深度预算契约成文；缺预算守恒测试锚（④） | 测试 | S | P5 |
| API | 7 | 两档语义同形成文；缺 misuse 反例（async run、双解释器注入）compile_fail（③） | 测试 | S | P3 |
| Obs | 6 | EffectInterrupted 承诺成文；缺事件一致性测试归属+N/A 理由（⑤） | 契约裁决 | S | P5 |
| **Test** | **6** | **P1**。NoFx 直测已在案（#258 `nofx_direct.rs` 2 测，D-258-G03 confirmed-fixed）但分值未随复认（⑨）；10 需变异+判别矩阵（①） | 契约裁决+测试 | M | **P1** |
| Doc | 7 | T03 全格 covered；缺 N/A 清单（②） | 文档 | S | P3 |

### G04 回灌与订阅（skeleton）— Corr8 Conc8 Res7 API8 Obs7 Test8 Doc8
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 两路径+Drop 三态钉死；缺竞争态/静默态切换窗口确定性测试 | 测试 | M | P5 |
| Conc | 8 | 竞争/静默线性化语义成文；缺 unsubscribe×dispatch 交错矩阵（⑦） | 测试 | M | P5 |
| Res | 7 | 拒绝计数+停机窗显式化；订阅者集合容量/上界声明缺 | 文档 | S | P5 |
| API | 8 | must_use 双拦截+compile_fail×2；缺组级反例（③） | 测试 | S | P3 |
| Obs | 7 | teardown panic 计数读侧；缺计数-摘除一致性测试（⑤） | 测试 | S | P5 |
| Test | 8 | 8 直测+compile_fail×2+infra 线性化面；10 需变异（①） | 测试 | M | P5 |
| Doc | 8 | 对照表成文；缺 N/A 清单（②） | 文档 | S | P3 |

### G05 Store / Driver（skeleton）— Corr8 Conc8 Res7 API8 Obs7 Test8 Doc8
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 七条契约+两例外+对照表成文；契约级故障注入矩阵在实现组计分（⑧）；rustdoc 引 gitignored 路径注记已修（#258，⑨ 复认余项） | 测试 | M | P5 |
| Conc | 8 | 线性化/停机/死锁边界成文；确定性竞态矩阵在 G32 计分——缺归属声明 | 文档 | S | P5 |
| Res | 7 | 深度预算/拒绝/停机排空上界成文；排空上界量化锚缺（④） | 测试 | S | P5 |
| API | 8 | 六方法全契约+非 dyn-safe 显式声明+consumer-sim；缺组级反例（③） | 测试 | S | P3 |
| Obs | 7 | fail-visible 四条各有可见面；缺读侧-事件一致性测试（⑤） | 测试 | S | P5 |
| Test | 8 | infra 十文件消费面；10 需变异（①） | 测试 | M | P5 |
| Doc | 8 | T04/T05 全 covered；缺 N/A 清单（②） | 文档 | S | P3 |

### G06 持久化端口（skeleton）— Corr8 Conc7 Res7 API8 Obs6 Test7 Doc8（终审改：Corr 8 / Conc 7 / Res 7）
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 五条契约+typed 面+compile_fail；append doc 范围错位已修（#258）但分值未复认（⑨）；端口级故障注入大部分在实现侧（⑧） | 契约裁决+测试 | S | P5 |
| Conc | 7 | 单写者显式声明；多进程编排 N/A 理由缺成文 | 契约裁决 | S | P5 |
| Res | 7 | flush 边界/恢复三态/谎报禁令成文（#106 闭环）；缺实现侧守恒测试引用链 | 文档 | S | P5 |
| API | 8 | 关联类型化+non_exhaustive；缺组级反例（③） | 测试 | S | P3 |
| Obs | 6 | typed Err 面；「无事件」N/A 理由缺（⑤） | 契约裁决 | S | P5 |
| Test | 7 | 端口三态+typed 拒绝直测；10 需端口级故障注入矩阵+变异（⑧①） | 测试 | M | P5 |
| Doc | 8 | 全格 covered+措辞已修；缺 N/A 清单（②） | 文档 | S | P3 |

### G07 效果汇（skeleton）— Corr7 Conc7 Res7 API8 Obs6 Test7 Doc7
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 7 | 全有或全无+时点保留+溢出传回钉死；缺 drain_map mapper panic 中途态守恒矩阵（⑧） | 测试 | M | P5 |
| Conc | 7 | `&mut` 单写者成文；并发面 N/A 理由缺 | 契约裁决 | S | P5 |
| Res | 7 | 租约三面（all/upto/RAII）成文；缺额度守恒 property（all/upto 混用）（⑥） | 测试 | M | P5 |
| API | 8 | 静态分派零装箱+非 dyn-safe 声明；缺反例 compile_fail（③） | 测试 | S | P3 |
| Obs | 6 | overflowed 读侧；观测主面归实现方——N/A 理由缺（⑤） | 契约裁决 | S | P5 |
| Test | 7 | upto 直测已补 skeleton 侧（#258 `sink_lease_upto.rs` 3 测 confirmed-fixed）——分值复认缺（⑨）；10 需变异（①） | 契约裁决+测试 | S | P5 |
| Doc | 7 | doc 内嵌测量数字规范；缺 N/A 清单（②） | 文档 | S | P3 |

### G08 时间源（skeleton）— Corr8 Conc8 Res7 API8 Obs6 Test7 Doc8
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | std 坑面七条逐条钉死；缺跨平台 Instant 实弹向量（macOS 巨 Duration panic 面）（P4） | 测试 | M | P4 |
| Conc | 8 | Send+Sync+dyn-safe 测在案；缺 MockClock 并发推进语义测试 | 测试 | S | P5 |
| Res | 7 | 溢出 fail-closed；无泄漏面——N/A 理由缺（⑤） | 契约裁决 | S | P5 |
| API | 8 | 双口分流类型层强制；缺两面混用反例（③） | 测试 | S | P3 |
| Obs | 6 | 无事件面（读数型端口）——N/A 理由缺（⑤） | 契约裁决 | S | P5 |
| Test | 7 | 11 内联测+doctest 在案（过期注记已修，final-review #2）；10 需变异（①） | 测试 | M | P5 |
| Doc | 8 | armor 逐条对表 std 文档；缺 N/A 清单（②） | 文档 | S | P3 |

### G09 配置契约（skeleton）— Corr7 Conc7 Res6 API8 Obs6 Test6 Doc7
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 7 | fail-visible 全词表+NotUnicode≠Missing 钉死；缺 OsString 保真平台实弹向量（Windows 非 UTF-8 env）（P4） | 测试 | M | P4 |
| Conc | 7 | Send+Sync+dyn 对象安全测在案；并发 load 语义声明缺 | 文档 | S | P5 |
| Res | 6 | 无资源面（纯计算）——N/A 理由缺（上限治理在 infra G54 面）（⑤） | 契约裁决 | S | P5 |
| API | 8 | 三层覆盖链分工成文+错误词表跨层同住；缺组级反例（③） | 测试 | S | P3 |
| Obs | 6 | typed 错误 Display 含键名+source 链；「无事件」N/A 理由缺（⑤） | 契约裁决 | S | P5 |
| **Test** | **6** | **P1**。16 直测覆盖契约全语义、D-252-1 扣分理由已消解（phase2 复核）——分值复认归独立评审（⑨）；10 需变异+env 面 property（①⑥） | 契约裁决+测试 | S | **P1** |
| Doc | 7 | armor 逐条+doctest 全语义演示；缺 N/A 清单（②） | 文档 | S | P3 |

### G10 可观测字段（skeleton）— Corr8 Conc8 Res8 API8 Obs8 Test8 Doc8
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 序/覆盖/COW/NaN 全钉死；缺 merge 重复键/规模 property（⑥） | 测试 | M | P5 |
| Conc | 8 | 无并发写（&mut 独占）+共享只读安全成文；缺共享副本并发读模型验证 | 模型验证 | M | P5 |
| Res | 8 | 零分配稳态有 alloc 计量（skeleton 独一份）；缺大袋 merge 峰值锚（④） | 测试 | S | P5 |
| API | 8 | non_exhaustive+COW 值语义+零依赖；缺组级反例（③） | 测试 | S | P3 |
| Obs | 8 | 本组即观测值面（自证完整）；缺与 G31/G46 三口径对照表落 docs/reference.md | 文档 | S | P5 |
| Test | 8 | 14 直测含分配判别力；10 需变异（①） | 测试 | M | P5 |
| Doc | 8 | armor 七条+收窄声明；缺 N/A 清单（②） | 文档 | S | P3 |

### G11 配置 lint 阶段表（skeleton）— Corr8 Conc8 Res7 API8 Obs7 Test8 Doc8
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 归属/短路/快照作用域全钉死（含真毒化）；缺递归深度栈溢出边界守护向量 | 测试 | S | P5 |
| Conc | 8 | 快照后锁外+毒化恢复+并发注册/post_process 测在案；缺多类型并发交错矩阵（⑦） | 测试 | M | P5 |
| Res | 7 | 无泄漏面+OnceLock 快路径；进程级注册表膨胀上界声明缺（⑤） | 契约裁决 | S | P5 |
| API | 8 | 泛型分表+compile_fail 拒借用型；缺组级反例（③） | 测试 | S | P3 |
| Obs | 7 | LintError.stage 归属+name() 读侧；stage 执行无事件面——N/A 理由缺（⑤） | 契约裁决 | S | P5 |
| Test | 8 | 24+1 直测含真毒化（判别力最强之一）；10 需变异（①） | 测试 | M | P5 |
| Doc | 8 | T12 全 covered+armor；缺 N/A 清单（②） | 文档 | S | P3 |

### G12 日志路径契约（skeleton）— Corr8 Conc8 Res7 API8 Obs6 Test6 Doc8
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 契约面小而完整（phase2 判 8=上限）；行为在实现方（G40）——缺实现兑现引用链（⑤） | 文档 | S | P5 |
| Conc | 8 | Send+Sync+dyn-safe 测在案（上限）；并发 log_root 调用语义声明缺 | 文档 | S | P5 |
| Res | 7 | 无资源面——N/A 理由缺（⑤） | 契约裁决 | S | P5 |
| API | 8 | 与 Clock/ConfigPort 同构形状；缺实现方 panic 语义 misuse 反例（③） | 测试 | S | P3 |
| Obs | 6 | 无事件面（解析型端口）——N/A 理由缺（⑤） | 契约裁决 | S | P5 |
| **Test** | **6** | **P1**。真实证据面薄：直测仅 2+doctest，消费面两文件在 infra；10 需替身/实现侧专项矩阵+变异（①）。上限理由（「再高无对象」）需成文 | 测试+契约裁决 | M | **P1** |
| Doc | 8 | T13 全 covered；缺 N/A 清单（②） | 文档 | S | P3 |

### G13 变更通知（skeleton）— Corr7 Conc7 Res6 API8 Obs7 Test7 Doc8【关键域】
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 7 | #255 裁定「丢唤醒窗不存在」+4 确定性测在案；缺五窗核对的可执行测试化（现=论证+4 测） | 测试 | M | P2 |
| Conc | 7 | 五窗+会合零 sleep 测钉死；缺并发订阅/退订×投递交错矩阵（⑦） | 测试 | M | P2 |
| Res | 6 | 摘除闸恰一次/无下溢钉死；「O(1) 非阻塞=宿主义务不可检测」的违反面测试策略与上界声明缺 | 契约裁决 | M | P2 |
| API | 8 | 独立登记面+must_use compile_fail；缺组级反例（③） | 测试 | S | P3 |
| Obs | 7 | panic 摘除计数/成因+闭门登记计数成文；缺计数-摘除一致性测试（⑤） | 测试 | S | P2 |
| Test | 7 | 12 infra 确定性测+3 doctest；10 需变异（①） | 测试 | M | P5 |
| Doc | 8 | #255 补 2 条契约+对标节；缺 N/A 清单（②） | 文档 | S | P3 |

### G14 解析端口（skeleton）— Corr7 Conc7 Res6 API8 Obs6 Test7 Doc7
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 7 | 词表语义+注入红线成文；端口零实现——LIFO 配对判别测试在替身/实现侧（G36 面）计分；缺归属声明 | 文档 | S | P5 |
| Conc | 7 | dyn-safe 测+纯计算；N/A 理由缺（⑤） | 契约裁决 | S | P5 |
| Res | 6 | 无资源面；输入上限治理归实现——N/A 理由缺（⑤） | 契约裁决 | S | P5 |
| API | 8 | 词汇自持+关联 Err+non_exhaustive；缺补充反例（③） | 测试 | S | P3 |
| Obs | 6 | typed Err+禁静默降级承诺；缺降级披露一致性测试（⑤） | 测试 | S | P5 |
| Test | 7 | 直测+doctest+替身消费面；10 需变异（①） | 测试 | M | P5 |
| Doc | 7 | 形状纪律表+拍板点成文；缺 N/A 清单（②） | 文档 | S | P3 |

### G15 池契约（skeleton）— Corr8 Conc8 Res7 API8 Obs7 Test8 Doc8
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 事前校验/缩容不夺借出/审计对账键成文+直测；缺 watermark>1.0 中间态宿主判定样例 | 测试 | S | P5 |
| Conc | 8 | plain `&self`+票据 RAII；并发订阅替换×投递交错矩阵在实现侧（G47）计分——缺归属声明 | 文档 | S | P5 |
| Res | 7 | 溢出丢弃计数化+空洞显式证据成文；容量环守恒测试锚缺（④） | 测试 | S | P5 |
| API | 8 | 关联 Tuning/Metrics+Borrow 核心形；缺组级反例（③） | 测试 | S | P3 |
| Obs | 7 | 审计事件流+水位读数；缺空洞对账键一致性测试（⑤） | 测试 | S | P5 |
| Test | 8 | 6 直测+infra 并发投递面；10 需变异（①） | 测试 | M | P5 |
| Doc | 8 | T17 全 covered+理念→契约映射表；缺 N/A 清单（②） | 文档 | S | P3 |

### G16 视图契约（skeleton）— Corr8 Conc7 Res7 API8 Obs6 Test7 Doc8
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 布局闸/序列语义/指针子集成文+golden 字节背书（D-247-3 fixed，注记已修）；缺 PayloadTag 分段纪律的运行时校验测试（现为文档纪律） | 测试 | S | P5 |
| Conc | 7 | Send+哨兵 Sync 门槛成文；读侧无共享态——N/A 理由缺（⑤） | 契约裁决 | S | P5 |
| Res | 7 | 装配期一次捕获/登记序身份成文；绑定数上界声明缺 | 文档 | S | P5 |
| API | 8 | 冻结条款+bound 纪律+non_exhaustive；缺组级反例（③） | 测试 | S | P3 |
| Obs | 6 | 未知 tag 跳过+计数+降级提示承诺；读侧一致性测试在 G39 计分——缺归属声明（⑤） | 契约裁决 | S | P5 |
| Test | 7 | golden+差分证据链已入库；skeleton 本体面小；10 需变异（①） | 测试 | M | P5 |
| Doc | 8 | 布局表/分段表/M6 冻结条款；缺 N/A 清单（②） | 文档 | S | P3 |

### G17 退避延迟（std-ext）— Corr8 Conc8 Res8 API8 Obs6 Test7 Doc7
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 边界含 u32::MAX 饱和（D-251-4 翻案，基线扣分理由过期——⑨ 修注）；缺 attempts 全域 property（⑥） | 测试 | M | P5 |
| Conc | 8 | 无状态纯函数结构性满分面；缺「任何线程并发调用安全」一句声明 | 文档 | S | P5 |
| Res | 8 | 零分配零资源；缺 alloc 锚（④） | 测试 | S | P5 |
| API | 8 | 单函数窄面稳定；N/A 理由缺（⑤） | 契约裁决 | S | P5 |
| Obs | 6 | 零事件=契约且 purity 测试钉死；「零事件契约」显式声明格式缺（⑤） | 文档 | S | P5 |
| Test | 7 | 5 测+doctest（LLVM 折叠风险按 #245 方法论）；缺属性+变异（①⑥） | 测试 | M | P5 |
| Doc | 7 | 模块头+函数 doc 完整；缺 N/A 清单（②） | 文档 | S | P5 |

### G18 缓存（std-ext）— Corr8 Conc7 Res6 API7 Obs6 Test8 Doc8（终审改 6 维）【关键域 + #271】
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 语义拍板表+doctest+淘汰序全测；缺长稳态并发不变量断言（随机操作序列+模型对拍） | 模型验证 | L | P2 |
| Conc | 7 | 线性化点写明+三类锁外面探针钉死（D-251-1 fixed-partial 残面=Eq/V::clone 锁内已裁决）；缺多线程线性化序断言面（⑦） | 测试 | L | P2 |
| **Res** | **6** | **P1**。容量上界构造期必填+cap 断言在案；缺峰值内存/回收路径实测锚（④）。**#271 上下文**：锁外化裁决=「契约层可行、性能全臂负收益、不实施」（`cache-lockout-design.md`：原型+6 握手测+3 loom 模型+12 轮配对全在 `verify/2026-12-13-wave2/271-prototype/`）——本格修复=按现状做内存上界实测 + 把 #271 证据链引用进证据列；重开触发条件已定义（§8），不属本票 | 测试+契约裁决 | M | **P1** |
| API | 7 | 四件套语义同源+owned 返回契约+semver 闸；缺 misuse 反例（跨锁引用、重入同缓存死锁契约）（③） | 测试 | M | P3 |
| Obs | 6 | embed 五类+订阅者三不害测试钉死；缺事件语义与文档一致性抽查面（⑤） | 测试 | S | P2 |
| Test | 8 | ~40 测含判别力对照/变异锚（M-cache-01 killed）；10 需变异全量+并发长跑（①） | 测试 | L | P2 |
| Doc | 8 | 锁边界契约/否决记录/拍板表极完整；缺消费者侧外部示例+平台差异清单（②③） | 文档 | S | P2 |

### G19 时间格式化（std-ext）— Corr8 Conc8 Res8 API8 Obs6 Test7 Doc7
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 26 项 r/s 套件+往返 fuzz+字典序性质（基线扣分理由部分过期——⑨ 修注）；缺属性测试常驻化（现固定种子单测形）（⑥） | 测试 | M | P5 |
| Conc | 8 | 无状态纯函数；并发安全声明句缺 | 文档 | S | P5 |
| Res | 8 | 分配恒 1 次（doc）；缺 alloc 锚（④） | 测试 | S | P5 |
| API | 8 | 双向对称+typed 错误带行列；N/A 理由缺（⑤） | 契约裁决 | S | P5 |
| Obs | 6 | 错误携带位置与原因；运行时事件面 N/A——理由显式化缺（⑤） | 文档 | S | P5 |
| Test | 7 | 31 测全绿；缺变异+属性全量化（①⑥） | 测试 | M | P5 |
| Doc | 7 | humantime 逐条对表+单位语义表；缺 N/A 清单（②） | 文档 | S | P5 |

### G20 编码（std-ext）— Corr8 Conc8 Res8 API8 Obs6 Test7 Doc7
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | RFC 官方向量+病态输入全矩阵+错误文案逐字（基线扣分理由基本过期——⑨ 修注）；缺随机往返 property（⑥） | 测试 | M | P5 |
| Conc | 8 | 无状态纯函数；声明句缺 | 文档 | S | P5 |
| Res | 8 | 返回面 1 次分配结构性；缺 alloc 锚（④） | 测试 | S | P5 |
| API | 8 | 显式策略参数化无静默默认；N/A 理由缺（⑤） | 契约裁决 | S | P5 |
| Obs | 6 | 错误带偏移与字节值+Display 契约钉死；N/A 理由缺（⑤） | 文档 | S | P5 |
| Test | 7 | 27 测+doctest 密集；缺属性+变异（①⑥） | 测试 | M | P5 |
| Doc | 7 | RFC 条款逐条对表；缺 N/A 清单（流式/增量面不适用声明）（②） | 文档 | S | P5 |

### G21 文件系统（std-ext）— Corr7 Conc7 Res6 API8 Obs6 Test8 Doc8（终审改：Corr 7 / Test 8 / Doc 8）
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 7 | 威胁模型显式化+symlink/权限 3 测（unix 臂 CI 绿）；缺跨平台矩阵+故障注入扩展（磁盘满/权限突变中途态）（⑧P4） | 测试 | L | P4 |
| Conc | 7 | check-then-use 窗口显式声明+同 pid 并发唯一性测；**TOCTOU 替换竞态仅声明无确定性测试**——升 10 实质障碍 | 测试 | L | P4 |
| Res | 6 | temp RAII+清理失败记录+部分失败计数申报；缺句柄泄漏/中途 panic 资源回收实测锚（④） | 测试 | M | P5 |
| API | 8 | builder 形配置+typed 错误族+semver 闸；consumer-sim 覆盖面核对 fsx 缺（③） | 测试 | S | P3 |
| Obs | 6 | embed 分级规范+panic 边界 #207；缺事件语义/字段一致性测试面（⑤） | 测试 | M | P5 |
| Test | 8 | 45+ 测含 unix 臂+判别力反例；缺变异+故障注入矩阵（①⑧） | 测试 | L | P4 |
| Doc | 8 | 威胁模型节+逐坑 armor 头注；缺消费者侧外部编译示例（②） | 文档 | S | P3 |

### G22 稳定哈希（std-ext）— Corr8 Conc8 Res8 API8 Obs6 Test6 Doc7
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 官方向量+变体反向+分支覆盖梯子；缺长输入随机 property（⑥） | 测试 | M | P5 |
| Conc | 8 | 无状态纯函数；声明句缺 | 文档 | S | P5 |
| Res | 8 | 零分配有计数器实测记录（doc 本地留存）；缺仓内 alloc 锚（④） | 测试 | S | P5 |
| API | 8 | 升级协议（新函数名+版本递增）文档化；N/A 理由缺（⑤） | 契约裁决 | S | P5 |
| Obs | 6 | 错误 fail-visible；无事件面 N/A——理由缺（⑤） | 文档 | S | P5 |
| **Test** | **6** | **P1**。12 测强判别力（变体漂移/端序写错必炸）与分值 6 存在张力（phase2 建议复核）——分值复认归独立评审（⑨）；升 10 缺「仓内冻结跨 release 快照文件」（官方向量等效 golden 但非仓内冻结）+变异（①） | 契约裁决+测试 | S | **P1** |
| Doc | 7 | 七坑对表+红线+稳定承诺节；缺 N/A 清单（平台差异句）（②） | 文档 | S | P5 |

### G23 ID 生成（std-ext）— Corr8 Conc8 Res8 API8 Obs6 Test7 Doc8
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 单调/回拨/溢出/重放全测（RandomId 6 测已落——基线扣分过期，⑨ 修注）；缺跨重启恢复 N/A 声明+property（⑥） | 文档+测试 | S | P5 |
| Conc | 8 | 多线程突发唯一性+process_registry 并发测；缺有界注册并发拒绝压测（⑦） | 测试 | M | P5 |
| Res | 8 | 有界注册表上界显式+批量单 syscall；内存水位锚缺（④） | 测试 | S | P5 |
| API | 8 | typed 错误族+[random] 门控边界清晰；N/A 理由缺（⑤） | 契约裁决 | S | P5 |
| Obs | 6 | 无事件面（纯值域）N/A；错误 Display 契约在——理由成文缺（⑤） | 文档 | S | P5 |
| Test | 7 | 21+6 测含 fail-closed 全反例；缺变异（①） | 测试 | M | P5 |
| Doc | 8 | 熵纪律 armor+两套 id 分工；缺 N/A 清单（②） | 文档 | S | P5 |

### G24 迭代器扩展（std-ext）— Corr8 Conc8 Res8 API8 Obs6 Test7 Doc7
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 语义锚逐件对表 itertools+易漂移语义全钉死；缺 size_hint 一致性 property（⑥） | 测试 | M | P5 |
| Conc | 8 | 惰性适配器无共享状态；并发语义声明句缺 | 文档 | S | P5 |
| Res | 8 | 零额外分配结构性；缺 alloc 锚（④） | 测试 | S | P5 |
| API | 8 | 5 件窄面+邻名对照表防漂移；N/A 理由缺（⑤） | 契约裁决 | S | P5 |
| Obs | 6 | EitherOrBoth/MinMaxResult Debug 全形；无事件面 N/A 理由缺（⑤） | 文档 | S | P5 |
| Test | 7 | ~45 测含复活型底源/夹逼/零推进判别力项；缺属性+变异（①⑥） | 测试 | M | P5 |
| Doc | 7 | 语义锚表+std 对照表+收窄声明；缺 N/A 清单（②） | 文档 | S | P5 |

### G25 JSON 双模解码（std-ext）— Corr8 Conc8 Res8 API8 Obs6 Test7 Doc7
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 双模/字面量边界/位置语义/超限语义全测（基线「借用面」扣分口径不符已澄清——⑨ 修注）；缺注释变换面 property（病态 JSON 深矩阵归 serde_json 底座）（⑥） | 测试 | M | P5 |
| Conc | 8 | 无状态纯函数；声明句缺 | 文档 | S | P5 |
| Res | 8 | MAX_INPUT_BYTES 硬上界+分配上界测试在案；缺失败路径分配锚（④） | 测试 | S | P5 |
| API | 8 | 三入口对称+typed 错误+feature 隔离矩阵（json 单开 CI 步）；N/A 理由缺（⑤） | 契约裁决 | S | P4 |
| Obs | 6 | 错误带行列；无事件面 N/A 理由缺（⑤） | 文档 | S | P5 |
| Test | 7 | 13 测含分配上界判别力测；缺属性面（⑥） | 测试 | M | P5 |
| Doc | 7 | 位置约定/容量论证/来源判据；缺 N/A 清单（非 JSONC 全集声明）（②） | 文档 | S | P5 |

### G26 路径工具（std-ext）— Corr8 Conc8 Res8 API8 Obs6 Test8 Doc7
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 词法/物理分域+越界矩阵+verbatim 剥除/透传；缺 Windows verbatim 深矩阵 CI 化（现靠本机）（P4） | 测试 | M | P4 |
| Conc | 8 | env 注入隔离 CI 单线程步；声明句缺 | 文档 | S | P5 |
| Res | 8 | alloc 锚全测且与 doc 逐字一致（13 组最佳样板）；缺失败路径锚（④） | 测试 | S | P5 |
| API | 8 | 分域命名+typed 错误族；N/A 理由缺（⑤） | 契约裁决 | S | P5 |
| Obs | 8 | 错误携带策略语义（CaseStrategy）；无事件面 N/A——理由成文缺（⑤） | 文档 | S | P5 |
| Test | 8 | 40+ 测三文件+alloc 判别力对照；缺 normalize∘simplify 幂等 property+变异（①⑥） | 测试 | M | P5 |
| Doc | 7 | 平台双定义文档化；缺 N/A 清单（②） | 文档 | S | P5 |

### G27 限流（std-ext）— Corr8 Conc7 Res6 API7 Obs6 Test8 Doc8（终审改：Corr 8 / Conc 7 / Test 8 / Doc 8）
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 记账守恒+钟回拨确定性测（D-251-5 翻案）；缺浮点极端系统矩阵（rate→0⁺/极大窗长）（⑥） | 测试 | M | P5 |
| Conc | 7 | 结算内核单临界区+锁外睡眠探针+守恒压测；缺公平性/饥饿的可复现调度测试（现=活性论证无确定性测）（⑦） | 测试 | M | P2 |
| Res | 6 | 容量上界+超容量立即拒+等待轮次有界；waiter 有界性口径需更新（公平性显式化后 sleep 循环上限=线程数）+守恒量化锚（④） | 契约裁决+测试 | S | P5 |
| API | 7 | try/block 双面+Sleeper 同源绑定；缺与 retry/backoff 组合语义示例 | 文档 | S | P3 |
| Obs | 6 | embed 两 target 分级+不参与语义（issue#205）；缺事件-结果一致性测试面（⑤） | 测试 | S | P5 |
| Test | 8 | 17 测+探针组+每坑一测 armor 表；缺变异+长稳态（①） | 测试 | M | P5 |
| Doc | 8 | 姿态拍板+Guava 差异表+公平性条款；缺 N/A 清单（②） | 文档 | S | P5 |

### G28 重试（std-ext）— Corr8 Conc7 Res7 API8 Obs6 Test8 Doc7（终审改：Corr 8 / Test 8）
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 裁决序/预算投影/耗尽回灌/panic 语义全测（D-251-4 翻案）；缺任意政策参数 attempts 上界 property（⑥） | 测试 | M | P5 |
| Conc | 7 | 双闸有界+异步取消安全（drop 全停测）；缺并发取消×睡眠竞争确定性测（现单 future 视角）（⑦） | 测试 | M | P2 |
| Res | 7 | 次数/预算双闸=时间资源上界；缺 alloc 锚（async 首试零分配已有测可复认升 8，④⑨） | 契约裁决+测试 | S | P5 |
| API | 8 | 同步/异步逐字同语义+T22/T23 登记在案；N/A 理由缺（⑤） | 契约裁决 | S | P3 |
| Obs | 6 | embed 三 target+「typed 结果先成形/睡眠先落/事件才发」序成文；缺事件-结果一致性测试面（⑤） | 测试 | S | P5 |
| Test | 8 | 25 测双面+取消安全+预算投影判别力；缺变异（①） | 测试 | M | P5 |
| Doc | 7 | 姿态/armor/幂等红线/异步墙钟口径差异全文档化；缺 N/A 清单（同步面阻塞语义声明句）（②） | 文档 | S | P5 |

### G29 定时调度器（std-ext）— Corr8 Conc7 Res6 API8 Obs8 Test8 Doc7（终审改：Corr 8 / Conc 7 / Obs 8）【关键域】
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | D-251-2/3 双翻案+语义拍板表全测；缺状态机变异（M-scheduler-01/02 中 C3 kill-patch 待并 #263）+长时间漂移实测；SettleGate/Shared 内核逐行推演为浅审覆盖声明面——10 前需补全推演（⑧①） | 测试+模型验证 | L | P2 |
| Conc | 7 | 线性化点/取消不可撤窗/重入合法/多 worker 钉死；缺并发注册×取消×close 确定性交错矩阵（现并发注册仅 1 测）（⑦） | 测试 | L | P2 |
| Res | 6 | 墓碑摊还 O(4) 证明+额度恰一次释放+close 全清；缺内存水位锚+句柄泄漏 alloc 量化（④） | 测试 | M | P2 |
| API | 8 | 双形态 API+typed 错误族+RAII 句柄语义；缺组级反例（③） | 测试 | S | P3 |
| Obs | 8 | 14 埋点五 target+heap_len() GC 债诊断+panic_count 留痕；缺事件-状态一致性测试面（⑤） | 测试 | M | P5 |
| Test | 8 | 43+ 测五文件含判别力；缺变异+并发交错确定性（①⑦） | 测试 | L | P2 |
| Doc | 7 | 姿态节+墓碑机制节+#56 决定记录引用；缺 N/A 清单+worker 模型平台差异声明（②） | 文档 | S | P5 |

### G30 文本工具（std-ext）— Corr8 Conc8 Res8 API8 Obs6 Test7 Doc7
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | Strict/Lossy+偏移区间+截断边界全钉死；缺大输入/病态输入专项矩阵（⑥） | 测试 | S | P5 |
| Conc | 8 | 纯函数零共享状态；无缺口（声明句可入 Doc） | 文档 | S | P5 |
| Res | 8 | 恰一次分配+O(min) 行宽结构性明确；缺 alloc 锚（④） | 测试 | S | P5 |
| API | 8 | 策略显式枚举+typed 错误+借用面；N/A 理由缺（⑤） | 契约裁决 | S | P5 |
| Obs | 6 | 错误自带定位=观测面；纯函数无事件面——不适用升分，N/A 理由缺（⑤） | 文档 | S | P5 |
| Test | 7 | 17 内联+9 doctest 含判别力（三角不等界）；缺变异（①） | 测试 | M | P5 |
| Doc | 7 | heck 对齐差异表+性能锚口径声明；「本地留存」锚需换入库数据或删引用（②） | 文档 | S | P5 |

### G31 埋点观测计数（std-ext）— Corr8 Conc8 Res8 API8 Obs7 Test7 Doc8
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | panic 边界+饱和计数+TLS 窗口隔离全测；关→开切换面 CI 编译覆盖已足——缺复认（⑨） | 契约裁决 | S | P5 |
| Conc | 8 | 原子计数+TLS 销毁期安全；无锁面——声明句缺 | 文档 | S | P5 |
| Res | 8 | 关=结构性零成本；开面字段禁格式化纪律成文；缺开路径分配锚（④） | 测试 | S | P5 |
| API | 8 | 双臂 cfg+同步责任成文（ADR 0005 双副本）；跨 crate 副本一致性无编译期保证——N/A 理由缺成文（⑤） | 契约裁决 | S | P5 |
| Obs | 7 | 计数读侧+target/级别规范成文；缺 enabled 路径成本计量（观测面本体缺测）（④） | 测试 | S | P5 |
| Test | 7 | 28+11+内联窗口三面；缺变异（①） | 测试 | M | P5 |
| Doc | 8 | 纪律四条+限制三条明示；缺 N/A 清单（②） | 文档 | S | P5 |

### G32 同步运行时核心（infra）— Corr8 Conc8 Res7 API8 Obs7 Test9 Doc8【关键域】
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | fail-visible 七条+事务边界+收据语义全测；缺故障注入矩阵化（⑧） | 测试 | L | P2 |
| Conc | 8 | 单写者排空环+排他排空 RAII+关闭线性化钉死；缺跨核争用确定性测试面（⑦） | 测试 | L | P2 |
| Res | 7 | 回灌预算+审计环容量+run-id 容量上界齐；缺饱和路径专项证据（⑧） | 测试 | M | P2 |
| API | 8 | typed 三态收据/报告族+#[non_exhaustive]+consumer-sim 在 CI；缺组级反例扩充（③） | 测试 | S | P3 |
| Obs | 7 | 八读数+审计发射沿+seq 空洞显形（与 G33 分账）；缺读数-事件一致性测试（⑤） | 测试 | M | P5 |
| Test | 9 | 18 集成文件+208 单元+unsafe_evidence 差分面；10 需变异全覆盖（①） | 测试 | L | P2 |
| Doc | 8 | 模块头契约兑现表+毒锁文案带出口；缺 N/A 清单（②） | 文档 | S | P3 |

### G33 审计事件流（infra）— Corr8 Conc8 Res7 API8 Obs7 Test8 Doc7【关键域】
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 九节点+双序号+病理终点三类成文并测；缺环饱和投递降级消费侧语义测试（validation-gap 在案，1–2 测可收）（⑧） | 测试 | S | P2 |
| Conc | 8 | 串行派发+回调重入+gate 代次全测；缺多订阅者交错确定性矩阵（⑦） | 测试 | M | P2 |
| Res | 7 | 有界环+待投递 FIFO+两处丢弃分账；缺饱和上限专项证据（⑧） | 测试 | S | P2 |
| API | 8 | 最小 API 面+Copy 事件值面；无 trait——N/A 理由成文缺（⑤） | 契约裁决 | S | P5 |
| Obs | 7 | 本组即观测面；seq 空洞对账键成文；缺对账键一致性测试（⑤） | 测试 | S | P2 |
| Test | 8 | 四专项集成+发射沿单元+跨组回归锚；缺变异（①） | 测试 | M | P5 |
| Doc | 7 | 生命周期重建协议 rustdoc 极详；九节点逐条 doc 收敛为表缺 | 文档 | S | P5 |

### G34 异步效果作用域（infra）— Corr7 Conc8 Res7 API8 Obs7 Test9 Doc8（终审改：Conc 8 / Test 9）【关键域】
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 7 | typed 终局五桶+截止口径诚实+双 runtime profile 测；M-fx-03 survivor kill-patch 待并（#264 OPEN）；缺时钟回拨/tokio 版本耦合面边界测试（①） | 契约裁决+测试 | M | P2 |
| Conc | 8 | 五步线性化序+准入×close 双线性化+自停机禁令全测（D-249-1 fixed）；缺跨 scope 并发停机矩阵化（⑦） | 测试 | M | P2 |
| Res | 7 | 三轴独立+typed 拒绝+许可至真退役归还（watchdog bound 6 测）；缺饱和上限证据（⑧） | 测试 | M | P2 |
| API | 8 | 双命名准入+typed NoRuntime 锁外预检+cancel-safe 清单；缺组级反例（③） | 测试 | S | P3 |
| Obs | 7 | FxCounts+五桶报告+telemetry 隔离（panic 归因不被顶替）；缺报告口径-文档一致性测试（⑤） | 测试 | S | P2 |
| Test | 9 | 43+ 测含 waker-seam 确定性竞态；10 需变异全覆盖（①） | 测试 | L | P2 |
| Doc | 8 | 阻塞边界三类表+cancel-safe 清单极完备；缺 N/A 清单（②） | 文档 | S | P3 |

### G35 脚本化测试替身（infra）— Corr8 Conc8 Res8 API8 Obs6 Test7 Doc7
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 四步脚本+fail-fast 纪律钉死；替身域正确性轴=可预测性——上限理由成文缺 | 契约裁决 | S | P5 |
| Conc | 8 | 经 FxScope 真实并发底座（非自造调度）；无自有锁面——N/A 理由缺（⑤） | 文档 | S | P5 |
| Res | 8 | 脚本队列出队即弃；N/A 理由缺（⑤） | 文档 | S | P5 |
| API | 8 | Script 枚举语义窄而明；ExpectedEffect 匹配面文档加厚缺 | 文档 | S | P5 |
| Obs | 6 | 替身无事件面（被测方观测归 runtime/audit）——N/A 理由缺（⑤） | 文档 | S | P5 |
| Test | 7 | 消费面广但无替身专项文件；错误注入面 Script 覆盖薄（Panic 单形、无载荷注入/挂起恢复注入）——#254 Phase 1「替身专项面」既定后续票范围 | 测试 | M | P5 |
| Doc | 7 | 标准形模板 doctest 可运行；与真实实现语义差异表缺（Phase 1 项） | 文档 | S | P5 |

### G36 解析测试替身（infra）— Corr8 Conc8 Res8 API8 Obs6 Test6 Doc7
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 罐装值+注入错误语义窄而明；可预测性上限理由成文缺 | 契约裁决 | S | P5 |
| Conc | 8 | Mutex+毒锁纪律；N/A 理由缺（⑤） | 文档 | S | P5 |
| Res | 8 | 记录 Vec 有界=脚本长度；N/A 理由缺（⑤） | 文档 | S | P5 |
| API | 8 | 与三端口形状 1:1+手写 Display/Error；N/A 理由缺（⑤） | 契约裁决 | S | P5 |
| Obs | 6 | 记录面即观测面；N/A 理由缺（⑤） | 文档 | S | P5 |
| **Test** | **6** | **P1**。无专项测试文件成立（evidence-missing(test)：覆盖=doctest+组合测试间接）——需建 `tests/parse_mock*.rs` 专项面（与 G35 同归「替身专项面」既定后续票）+变异（①） | 测试 | M | **P1** |
| Doc | 7 | 共享形状五条+零实现纪律成文；语义差异表缺 | 文档 | S | P5 |

### G37 JSONL 账本（infra）— Corr9 Conc8 Res8 API7 Obs7 Test8 Doc8（终审改 6 维）【关键域】
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 9 | 9 边界故障注入矩阵+恢复事务维持；10 需跨平台实弹注入全谱（unix/mac 真平台臂归 CI）+变异收口（M-journal-01/02 killed；M-journal-03 kill-patch 待并 #265 OPEN）（①） | 契约裁决+测试 | M | P2 |
| Conc | 8 | 发布协议并发面+毒锁纪律维持；缺并发 append×flush×reopen 交错矩阵（⑦） | 测试 | M | P2 |
| Res | 8 | 16 MiB 记录上界+恢复路径回收（.tmp 孤儿已修）维持；缺磁盘满路径守恒证据（⑧） | 测试 | S | P2 |
| API | 7 | T25 covered+DynJournal dyn-safe；snapshot stream 生命周期契约示例加厚缺 | 文档 | S | P3 |
| Obs | 7 | 恢复/截断/发布各节点可观测维持；缺节点-事件一致性测试（⑤） | 测试 | S | P2 |
| Test | 8 | 三专项文件 28 测+配对 bench；10 需 unix 实弹臂（本机不可证，CI 权威闸）+#263/#264/#265 合并后 runner 清单收口（kill_patch 块清理/expected 翻 killed）（①） | 契约裁决 | M | P2 |
| Doc | 8 | 平台耐久弱保证显式直通成文；缺 N/A 清单（②） | 文档 | S | P3 |

### G38 视图桥（infra）— Corr8 Conc7 Res7 API7 Obs7 Test8 Doc8（终审改 6 维）
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 两阶段发布+typed 错误族+配对基准维持；缺 Snapshot 一致性边界（partial projection 窗口）专项矩阵（⑧） | 测试 | M | P5 |
| Conc | 7 | 重入/竞态/并发发布 25+ 测维持；缺多订阅者交错确定性矩阵（⑦） | 测试 | M | P5 |
| Res | 7 | 旁路峰值 ≈1× 载荷维持；arena 水位上限证据已有测（arena_exhaustion_rolls_over_region_id）——缺文档化收口（④） | 文档 | S | P5 |
| API | 7 | 三 trait covered+错误族 typed；consumer-sim 反例复认（CI job 已覆盖，引用即可）（⑨） | 契约裁决 | S | P4 |
| Obs | 7 | poison resync/busy/typed fault 可观测维持；缺故障-事件一致性测试（⑤） | 测试 | S | P5 |
| Test | 8 | 78 测含 golden 差分与判别力注释；缺变异（①） | 测试 | M | P5 |
| Doc | 8 | wire golden 钉住+TS 差分声明维持；缺 N/A 清单（②） | 文档 | S | P4 |

### G39 区域读器（infra）— Corr8 Conc7 Res6 API7 Obs6 Test8 Doc8（终审改：Corr 8 / Test 8 / Doc 8）
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | typed 三态+越界矩阵+golden 夹具维持；缺敌意输入 property 面（⑥） | 测试 | M | P5 |
| Conc | 7 | seqlock 读侧（奇偶 seq/重试上限）钉死；缺真并发写读交错确定性测试（⑦） | 测试 | M | P5 |
| Res | 6 | 无自有分配面（借用 RawValue）；缺大区域内存峰值入档锚（④） | 测试 | S | P5 |
| API | 7 | TS 镜像以 Rust 为准声明维持；decode_batch 错误面示例缺 | 文档 | S | P4 |
| Obs | 6 | typed 读结局即观测面；失败计数读侧缺（⑤） | 测试 | S | P5 |
| Test | 8 | 30 测含 hostile_unique_ids/旁路平价；缺变异（①） | 测试 | M | P5 |
| Doc | 8 | 读器契约与 wire golden 一致维持；缺 N/A 清单（②） | 文档 | S | P4 |

### G40 日志落盘面（infra）— Corr8 Conc7 Res7 API7 Obs7 Test8 Doc8（终审改：Corr 8 / Res 7 / Doc 8）
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 脱敏正负矩阵+阶梯降级+超限整条丢弃全测；跨进程写语义契约已如实收窄——证据面薄（缺引用性测试样例）（⑤） | 测试 | M | P4 |
| Conc | 7 | 状态锁+锁外删除/删除失败计数；缺并发 prune×write 竞窗矩阵（⑦） | 测试 | M | P4 |
| Res | 7 | 1 MiB 事件上界+retention 双轴+当日豁免；缺磁盘满路径专项（⑧） | 测试 | M | P4 |
| API | 7 | T26 covered+resolver 注入面；FileSink 构造组合矩阵示例缺 | 文档 | S | P4 |
| Obs | 7 | 软失败告警+计数读侧+application keeps running 语义；缺降级路径事件一致性测试（⑤） | 测试 | S | P5 |
| Test | 8 | 29 测（2 文件 unix 门控归 CI）；缺变异（①） | 测试 | M | P4 |
| Doc | 8 | 耐久词「诊断级 vs 持久级」文档节维持；缺 N/A 清单（②） | 文档 | S | P4 |

### G41 日志门面绑定（infra）— Corr8 Conc7 Res7 API7 Obs7 Test8 Doc8（终审改 5 维）
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 幂等 init+fail-visible+EnvFilter 预设语义全测；缺多初始化顺序矩阵（log→tracing 桥交叉）（⑧） | 测试 | M | P4 |
| Conc | 7 | 槽位锁纪律（计数锁外/level 原子改写）；缺跨线程动态级可见性测试（⑦） | 测试 | S | P4 |
| Res | 7 | 每通道独立 sink 上界+drop 计数分账；缺扇出放大上界证据（④） | 测试 | S | P4 |
| API | 7 | T27 covered+封闭枚举通道；自定义 sink 组合示例矩阵缺 | 文档 | S | P4 |
| Obs | 7 | drop 计数可读+告警单向闸维持；缺告警-失败一致性测试（⑤） | 测试 | S | P5 |
| Test | 8 | 24 测含 10s 超时守卫判别力；缺变异（①） | 测试 | M | P4 |
| Doc | 8 | 通道红线（tracing#2874/#2400 调研落 doc）维持；缺 N/A 清单（②） | 文档 | S | P4 |

### G42 tracing 桥（infra）— Corr7 Conc7 Res6 API7 Obs7 Test8 Doc7（final-review 裁定后：Test 8 / Perf 5）
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 7 | 零吞+票据停桥钉死（#257 六分支桥级已落）；缺分支-上游事件一致性 property（⑥） | 测试 | S | P5 |
| Conc | 7 | G42-3 已由 D-257-1 复核 resolved（结构链+桥级并发 seq 单调测试在案）；缺多订阅者矩阵（⑦） | 测试 | S | P5 |
| Res | 6 | G42-2 分配计量已落（`tracingx_bridge_alloc.rs` 三臂）——Res 分值未随复认（⑨）；订阅格式化 3 allocs 残余归因 panic 机制已成文；10 需分配上界锚 | 契约裁决+测试 | S | P5 |
| API | 7 | 单函数面+capacity 直通；多订阅者组合示例缺 | 文档 | S | P5 |
| Obs | 7 | 本组即桥；字段词表稳定键成文；缺字段-事件一致性测试（⑤） | 测试 | S | P5 |
| Test | 8 | 六分支+并发 seq+分配计量三面已落（Test 6→8 已复认）；10 需变异（①） | 测试 | M | P5 |
| Doc | 7 | 性能锚口径如实标注；G42-4 span 取舍需显式记录+G42-5 criterion 数字对账回写 rustdoc（既定缺口） | 文档 | S | P5 |

### G43 内存治理（infra）— Corr8 Conc8 Res8 API8 Obs7 Test8 Doc7
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | fail-closed/覆盖不淘汰/max0 panic/键面不可达全钉死；Weak/Arc 存活形态边界已落（#259 +2 测，D-259-G43-weak confirmed-fixed）——分值复认缺（⑨）；10 需多线程窗口扩展 | 契约裁决+测试 | S | P5 |
| Conc | 8 | 累计面探针防假阴性+串行纪律；无锁面——上限理由成文缺 | 契约裁决 | S | P5 |
| Res | 8 | 上限+策略签名强制=结构性资源上界；上限理由成文缺 | 契约裁决 | S | P5 |
| API | 8 | 零依赖手写 Display/Error 同形纪律+Borrow 查找；consumer-sim 正反例扩充缺（③） | 测试 | S | P3 |
| Obs | 7 | LeakReport 双 delta+expect_empty 现场=本组观测面；小面上限理由成文缺（⑤） | 契约裁决 | S | P5 |
| Test | 8 | 16+2 测含并发波动与零分配锚；缺变异+多线程窗口（①） | 测试 | M | P5 |
| Doc | 7 | 类型级 doc 详（三段语义）；模块头偏简——三判据对照表缺 | 文档 | S | P5 |

### G44 内存池（infra）— Corr8 Conc8 Res8 API8 Obs7 Test8 Doc8（终审改：API 8 / Obs 7 / Doc 8）
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 超时面/硬上界/工厂 panic 回滚/resize 竞态收敛全测；缺饱和+取消+Drop 三态故障注入矩阵化（散在 27 测内）（⑧） | 测试 | M | P2 |
| Conc | 8 | resize×in-flight 收敛+CachePad 隔离；缺跨核争用确定性面（⑦） | 测试 | M | P5 |
| Res | 8 | max 硬上界竞争测+字节轴 opt-in+in_flight 可观测；缺饱和/溢出路径量化（⑧④） | 测试 | M | P5 |
| API | 8 | 三参封顶+逐调用必填超时+Borrow 统一读数；已达上限理由（快照语义 #248 不得误改）成文缺 | 契约裁决 | S | P3 |
| Obs | 7 | in_flight 五轴显式化+快照口径如实声明；已达小面诚实上限——理由成文缺 | 契约裁决 | S | P5 |
| Test | 8 | 27+2+19+2 四面覆盖；缺 Drop/析构序专项（现靠 objpool 交叉）+变异（①） | 测试 | S | P5 |
| Doc | 8 | in_flight/三态/快照口径 doc 详；acquire 四路径对照表化缺 | 文档 | S | P5 |

### G45 归还闸（infra）— Corr8 Conc8 Res8 API8 Obs6 Test6 Doc7
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 生产零检查 cfg 结构性保证；小面上限理由成文缺 | 契约裁决 | S | P5 |
| Conc | 8 | 两态 Mutex+Condvar 测试缝；N/A 理由缺（⑤） | 文档 | S | P5 |
| Res | 8 | 无资源持有；N/A 理由缺（⑤） | 文档 | S | P5 |
| API | 8 | doc(hidden)+cfg 门双保险封死误用面；N/A 理由缺（⑤） | 契约裁决 | S | P5 |
| Obs | 6 | 诊断语义=测试自身断言——N/A 理由缺（⑤） | 契约裁决 | S | P5 |
| **Test** | **6** | **P1**。独立证据文件已落（#259 `tests/return_gate.rs` 3 测，D-259-G45-file confirmed-fixed）——分值复认归独立评审（⑨）；10 需「测试→gate」消费映射清单防漂移+变异（①） | 契约裁决+测试 | S | **P1** |
| Doc | 7 | 窗口语义 doc 成文；「测试→gate」映射表写进 doc 缺 | 文档 | S | P5 |

### G46 分配位点（infra）— Corr8 Conc8 Res8 API8 Obs7 Test7 Doc7
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 8 条 armor 逐条对表测试+收窄声明；缺表间/跨平台布局向量补充（⑥） | 测试 | S | P5 |
| Conc | 8 | Relaxed 语义边界如实成文+串行纪律；无锁竞争面——上限理由成文缺 | 契约裁决 | S | P5 |
| Res | 8 | 静态表零堆零惰性初始化结构性；上限理由成文缺 | 契约裁决 | S | P5 |
| API | 8 | 宏+手工双登记口+find 反查；consumer-sim 反例（重名/独立表语义）缺（③） | 测试 | S | P5 |
| Obs | 7 | 本组即观测机制层；与 log-embed/CountingAllocator 三口径对照表落 docs/reference.md 缺（⑤） | 文档 | S | P5 |
| Test | 7 | 10 测+2 doctest+example；缺并发 bump 窗口饱和计数测试+变异（①） | 测试 | S | P5 |
| Doc | 7 | 心智模型+armor+收窄三段式完整；example 目录交叉引用缺 | 文档 | S | P5 |

### G47 线程池（infra）— Corr8 Conc8 Res7 API8 Obs7 Test8 Doc7【关键域】
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | SpawnGate 注入全谱+rollback 双守卫；resize×拒绝交互注入已落（#259 缩容×队满×不丢失 4 测）——分值复认缺（⑨）；10 需更宽组合矩阵（⑧） | 契约裁决+测试 | S | P2 |
| Conc | 8 | 单权威锁+账本/审计分锁+回调锁外+stale token 双守卫；缺跨核争用确定性面（⑦） | 测试 | L | P2 |
| Res | 7 | 队列 cap+core/max 上界+审计 pending FIFO 有界分账；缺饱和路径专项证据（⑧） | 测试 | M | P2 |
| API | 8 | 泛型 gate 默认零开销+typed 现场族+T28/T29 covered；consumer-sim 反例面缺（③） | 测试 | S | P3 |
| Obs | 7 | 池域审计环全谱（gate 快路径+代次+pending 分账）；缺审计饱和消费侧端到端（同 G33 缺口）（⑤） | 测试 | S | P2 |
| Test | 8 | 66 测七文件（含 #259 交互 4 测）；缺变异+交互矩阵加宽（①） | 测试 | M | P2 |
| Doc | 7 | 性能纪律四条+组合件边界成文；四策略语义对照表化缺（散于各类型 doc）（②） | 文档 | S | P2 |

### G48 对象池（infra）— Corr8 Conc8 Res8 API7 Obs7 Test9 Doc7（终审改 6 维）
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 四路径+双计数分账+钩子两相+unwind 防御全测（51 测+五钉子）；缺跨片转移故障注入矩阵（D-248-1 真实成本面行为钉子）（⑧） | 测试 | M | P2 |
| Conc | 8 | 分片+TLS last-hit+锁外钩子；缺跨核争用确定性面（⑦） | 测试 | L | P2 |
| Res | 8 | 宇宙硬上界+字节预算+降级轴分账+prune 臂；已达现证据上限——理由成文缺 | 契约裁决 | S | P5 |
| API | 7 | ByteBudget/Tuning/Metrics+Pooled/Owned 双形态；consumer-sim 反例（重入/降级语义）缺（③） | 测试 | S | P3 |
| Obs | 7 | shard_quotas 快照+双计数分账；缺审计饱和消费侧端到端（⑤） | 测试 | S | P2 |
| Test | 9 | 82 测四面+五钉子名实核对；10 需变异全覆盖（①） | 测试 | L | P2 |
| Doc | 7 | 模块 doc 四节全谱极详；四路径状态图化+ShardQuotaSnapshot 语义节缺 | 文档 | S | P2 |

### G49 池化线程池组合件（infra）— Corr8 Conc8 Res7 API8 Obs6 Test7 Doc7
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | panic/降级/并发归还三主面有测；深饱和×resize×caller_runs 组合注入已落（#259 combo 测）——分值复认缺（⑨）；10 需组合注入加宽（⑧） | 契约裁决+测试 | S | P5 |
| Conc | 8 | 组件面并发由组件保证+组合面并发归还测试；缺组合层竞争确定性测试（⑦） | 测试 | M | P5 |
| Res | 7 | 三轴口径成文+零溢出测试；饱和上界量化证据缺（④） | 测试 | S | P5 |
| API | 8 | 迁移面全记录+复用 RejectPolicy 不造第二套；小面上限理由成文缺 | 契约裁决 | S | P5 |
| Obs | 6 | degraded/rejected 双读数经组件 metrics 可达；组合层读数汇总口缺（⑤） | 测试 | S | P5 |
| Test | 7 | 8 测主交互面（+#259 注入）；缺变异+组合注入加宽（①） | 测试 | M | P5 |
| Doc | 7 | 模块 doc 五节完整；三轴口径图示化缺（②） | 文档 | S | P5 |

### G50 尺寸分类池（infra）— Corr7 Conc7 Res7 API8 Obs7 Test8 Doc8（终审改 5 维；issue 所指 Docs/API/Res 低分位点已按终审核验消除）
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 7 | 选档单调+降级不碰档位+非法表 fail-fast 全测；缺深档表/重复档值边界向量（⑥） | 测试 | S | P5 |
| Conc | 7 | 组合层无自有锁（档内 ObjectPool 保证）；缺跨档并发饱和测试面（⑦） | 测试 | M | P5 |
| Res | 7 | 聚合宇宙公式成文+字节轴共享饱和显式错；缺字节轴饱和回收量化证据（④） | 测试 | S | P5 |
| API | 8 | 双构造+handle origin 固定+降级显式；已达上限理由（类间不平衡=fail-closed 显式错非静默）成文缺 | 契约裁决 | S | P5 |
| Obs | 7 | per-class 张力+byte_budget/idle_bytes 快照；五轴表交叉引用已落 docs/reference.md——理由成文缺（⑤） | 契约裁决 | S | P5 |
| Test | 8 | 11 测含预算三面；缺故障注入矩阵（档内 panic 已由 ObjectPool 侧覆盖）+变异（①⑧） | 测试 | M | P5 |
| Doc | 8 | 语义契约节+消歧 doc 齐全；选档算法复杂度声明缺（②） | 文档 | S | P5 |

### G51 静态组合器（infra）— Corr8 Conc7 Res8 API8 Obs6 Test9 Doc8（终审改 4 维）
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 矩阵等价 28 测+预算 8 测全谱；缺跨层命名空间冲突 compile_fail 向量扩展（③） | 测试 | S | P5 |
| Conc | 7 | 纯委托+route_misses 原子计数；缺多线程组合写入面测试（现单写者模型依赖 store 侧）（⑦） | 测试 | M | P5 |
| Res | 8 | 分支预算三态+嵌套传播+panic 释放全测（−97% 峰值证据在案）；已达上限理由成文缺 | 契约裁决 | S | P5 |
| API | 8 | 12 参具名+宏双形态+编译期断言；consumer-sim 组合层反例缺（③） | 测试 | S | P3 |
| Obs | 6 | route_misses 读侧留痕在案；miss 留痕接入 embed 事件面的决策未成文（现纯读侧）（⑤） | 契约裁决 | S | P5 |
| Test | 9 | 66 测六文件含等价+预算矩阵；10 需变异全覆盖（①） | 测试 | L | P5 |
| Doc | 8 | 模块 doc 详+doctest 完整；宏展开形态对照表缺（②） | 文档 | S | P5 |

### G52 原地组合器（infra）— Corr8 Conc7 Res8 API8 Obs6 Test8 Doc7（终审改：Corr 8 / Res 8 / Test 8）
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 隔离/panic/溢出/快照四主面+28 测等价矩阵；嵌套链 panic 已补（#259 两测）——分值复认缺（⑨）；10 需更宽嵌套深度矩阵（⑧） | 契约裁决+测试 | S | P5 |
| Conc | 7 | T24 Concurrency 格 covered（State: Send+工作副本 Clone）；缺跨线程事务边界测试（⑦） | 测试 | M | P5 |
| Res | 8 | 预算溢出全有或全无+根快照一次；已达上限理由成文缺 | 契约裁决 | S | P5 |
| API | 8 | opt-in 零破坏+BufferedMut 桥接旧 Reducer；小面上限理由成文缺 | 契约裁决 | S | P5 |
| Obs | 6 | typed 拒绝三态（同 G51 预算面）；N/A 理由缺（⑤） | 文档 | S | P5 |
| Test | 8 | 32 测含等价矩阵（+#259 嵌套 panic 两测）；缺变异+并发快照读者面（①⑦） | 测试 | M | P5 |
| Doc | 7 | 语义边界三节+ADR 0012 引用；ADR 0012 实测包络表入 docs/reference.md 交叉引用缺（②） | 文档 | S | P5 |

### G53 停机编排（infra）— Corr8 Conc8 Res7 API8 Obs7 Test9 Doc8（终审改：Conc 8 / Test 9）【关键域】
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 8 | 11 行装甲表逐条对测+三态报告全谱；缺注册序错误（依赖序反置）的显式诊断读数（现为纯文档纪律）（⑤） | 测试 | M | P2 |
| Conc | 8 | 并发共享报告+重入双锚+容量闸全测（含 #249 附带 6 测）；缺多组件同时超时的确定性交错测试（⑦） | 测试 | M | P2 |
| Res | 7 | watchdog 容量闸+许可归还+超时仍占如实声明；缺许可泄漏压力测试（长 detached 存活矩阵）（④） | 测试 | M | P2 |
| API | 8 | RegisterError typed+报告值面+闭包装配形状；consumer-sim 反例面缺（③） | 测试 | S | P3 |
| Obs | 7 | 三段埋点+级别规范+live/peak 读数；缺埋点序（#121/#193）专项断言测试（该两行锚为浅审覆盖声明面）（⑤） | 测试 | M | P2 |
| Test | 9 | 21 测两文件覆盖装甲表主行；10 需变异全覆盖（①） | 测试 | L | P2 |
| Doc | 8 | 装甲表+埋点规范+sync 局限全谱；停机序依赖纪律独立成节引用 #249-7 缺（②） | 文档 | S | P3 |

### G54 配置文件读写（infra）— Corr9 Conc7 Res7 API7 Obs6 Test9 Doc7（终审改：Corr 9 / Res 7 / Test 9）
| 维 | 分 | 缺口 | 形态 | 量 | 优先 |
|---|---|---|---|---|---|
| Corr | 9 | 读入强制+深度闸两面统一+判别力守卫（12 测）维持；10 需故障注入全覆盖——save 写入中途失败注入（磁盘满/权限拒绝中途态）为 D-259-G54-save fixed-partial 悬置项（需 seam）（⑧） | 测试 | M | P5 |
| Conc | 7 | 一次性 builder 契约无共享句柄（并发臂显式 skip 双记录）；小面上限理由成文缺 | 契约裁决 | S | P5 |
| Res | 7 | 读入上限+深度上限双闸；缺 save 失败注入矩阵（同 Corr 项）（⑧④） | 测试 | M | P5 |
| API | 7 | builder 四层+typed 错误族+TOML 捷径；consumer-sim 反例面（env 层分离语义）缺（③） | 测试 | S | P4 |
| Obs | 6 | 错误面自带路径/limit/observed 现场；纯值面无事件需求——N/A 理由缺（⑤） | 文档 | S | P5 |
| Test | 9 | 26 测四文件含判别力守卫+残留守卫（unix 臂归 CI）；缺变异+save 失败注入（①⑧） | 测试 | M | P5 |
| Doc | 7 | 三层/四层/合并语义节全谱；TOML 翻译映射表（Datetime/toml_value_to_json 边界）缺（②） | 文档 | S | P5 |

---

## 2. P1 位点聚焦（次序 1，7 格）

| 格 | 现分 | 核心缺口 | 首动作 |
|---|---|---|---|
| G03 Test 6 | 6 | NoFx 直测已落（#258）未复认；变异/判别矩阵缺 | ⑨复认评审 + 变异点登记 |
| G09 Test 6 | 6 | 16 直测在案、扣分理由已消解未复认 | ⑨复认评审 |
| G12 Test 6 | 6 | 直测仅 2+doctest，专项面真实薄 | 建 `tests/logpath*.rs` 专项面 |
| G22 Test 6 | 6 | 分值与 12 测证据张力；缺仓内冻结快照文件 | ⑨复认评审 + 冻结向量文件 |
| G36 Test 6 | 6 | 无专项测试文件（evidence-missing 成立） | 建 `tests/parse_mock*.rs`（替身专项面票） |
| G45 Test 6 | 6 | 独立证据文件已落（#259）未复认 | ⑨复认评审 + 映射清单 |
| G18 Res 6 | 6 | 峰值/回收实测锚缺；#271 裁决=维持现状 | 内存上界实测 + 证据列引用 #271 链 |

注意：P1 中 4 格（G03/G09/G22/G45）的**主要动作是独立评审复认而非新工程**——符合 issue 原则「证据落地+独立评审后方可上调」，本票执行时应先走复认、再决定是否需要补测。

## 3. 批次建议

**依赖与约束**：
1. **变异覆盖主波受 runner 串行约束**：`scripts/mutation-runner.sh` 串行构建+共享独立 target；每变异红→绿两相。54 组 Test 变异登记是全票最长杆——建议先做「mutation target map 登记」（每组列 mutant ID/源码范围/对应测试/feature/runner 命令，纯文档+现有测试对表），再分批跑 runner。
2. **#263/#264/#265 合并是 G37/G34/G29 变异收口前置**（survivor kill-patch 在 OPEN PR 里；合并后 runner 清单收口动作在 mutation 报告已列）。
3. **G36/G35 替身专项面归 #254 Phase 1 既定后续票**（「替身专项面」），本票可引用其产出，不重复立票。
4. **G18 全组受 #271 裁决约束**：不重开锁外化；其 Res/Conc 缺口按「现状实测锚」路径走，原型/loom/配对产物可复用。
5. **scorecard 修注类发现**（G47 备注「D-248 族风险」部分过期、G53「并发 shutdown 测试待补」已过期、G54「单轮」实为三轮、G17/G19/G20/G23 基线扣分理由过期）归 PM 修注，不占本票实现批次；但影响对应格复认评审的输入，复认前先让 PM 落注。
6. **unix 实弹臂**（G21/G37/G40/G54 等）本地不可证，权威闸=CI 三平台；该类格的验证批次须等 CI run。

**批次划分**（P 为优先级；可并行性按文件所有权互斥判定，参照 execution-order 的域互斥经验）：

| 批 | 内容 | 格数≈ | 并行度 | 依赖 |
|---|---|---|---|---|
| A | P1 七格：4×复认评审（G03/G09/G22/G45 Test）+G12/G36 专项测试文件+G18 Res 实测锚 | 7 | 4–5 代理 | 无；G36 可挂替身专项面票 |
| B | P2 关键域 Conc/Corr 交错矩阵：G13/G34/G37/G47/G53/G29/G18（域互斥可并行） | ≈14 | 4 代理 | 无（不涉 runner） |
| C | P2 关键域 Test 变异登记+首批 runner（G32/G34/G37/G47/G48/G53）+survivor PR 合并收口 | ≈8 | 2（runner 串行） | #263/#264/#265 合并 |
| D | P3 契约层横切：G01–G16 的 Doc N/A 清单+NA 理由成文（②⑤，一次文献型扫尾覆盖数十格）+组级 consumer 反例子批（③） | ≈35 | 4–5 代理 | 无 |
| E | P4 跨面：unix 臂复认（CI 权威）、Windows verbatim/OsString 实弹、feature 单开面 doc 闸 | ≈18 | 3 | CI run |
| F | P5 长尾 A：全组 Test 变异 map 剩余（≈44 组登记+跑）——分 runner 子批 | ≈44 | 2（runner 串行） | 批 C 的 runner 排期 |
| G | P5 长尾 B：属性面（⑥）/alloc 锚（④）/故障注入（⑧）按域分派，与 F 并行（不同文件） | ≈60 | 4 代理 | 无 |
| H | 全表独立终审：逐格复核证据（次序 5）+ 升分评审 | 378 复核 | 2 | A–G 完成 |

**总批次估算**：**约 8 个批次**（A–H）；按 3–5 并行代理，墙钟约 3–4 个工作日。最长杆=F（变异 runner 串行），其次是 H（独立终审必须串行于全部整改之后）。若 mutation map 登记与 runner 执行解耦（先登记全部、再排 runner 批次），F 可压缩 1–2 批。

## 4. 覆盖声明

- 覆盖 **54/54 组 × 7 维 = 378/378 格**，无未覆盖格；Perf 维未列（归 #266）。
- 缺口描述以四份 phase2 审计记录（2026-12-13，基线 112d916）+ final-review（基线 ef0b21b）+ #271 设计验证（2026-12-13）为源；未做新源码读——phase2 记录断言面已经 final-review §1 抽查 54/54 全命中，本索引沿用其锚。
- 有效分核算：19 终审改分组（G06/G18/G21/G27/G28/G29/G34/G37/G38/G39/G40/G41/G44/G48/G50/G51/G52/G53/G54）按改分表合成；G42 按 final-review 裁定（Test 8/Perf 5）；其余组用基线值。G08/G16 注记修正已计入（不改分或 Test=7）。
- 已知 scorecard 滞后项（影响 P1 复认）：G03/G45（#258/#259 证据未复认）、G22（分值与证据张力）、G42 Res（#257 分配计量未复认）——均已在对应格标 ⑨。


## 5. 批次执行状态（2026-12-14 滚动补记）

| 批 | 状态 | 证据 |
|---|---|---|
| A | ✅ 完成 | 4 复认落分（9642d7f/7342601）+ G12/G36 专项 + G18 上界实测 |
| B | ✅ 完成 | 34 交错测入库（00289d3/4520645/7d73627），CI 绿 49192371623 |
| C | ✅ 完成 | 登记 map-batchC.md（4b911f6）+ runner v2.0.0（1586f63）+ 直杀 28/28 killed 0 survived（12d72b9e，logs=verify/mutation-work/logs）|
| D① | ✅ 完成 | doc-na-ledger.md 16 组 pending=0 + reference 注记（5043c43）|
| D② | ✅ 完成 | consumer-sim 反例 13 测/14 标签全红翻转实证（夹具内，gitignored；PM 实跑 10/10 绿；回执=task transcript BatchD2）|
| E | ✅ 完成 | unix-arm-recheck.md（70d5b81）+ release 门盲区补闸（log_resolver_home 首获 CI 通道）|
| F/G/H | 排队 | F 长尾登记分两半并行；G 属性面/alloc 锚；H 终审串行殿后 |

方法论资产：runner v2.0.0 --direct（Compiling 机器闸）；cd 法冷构建协议（manual-kill-results.md 勘误 v2）。
