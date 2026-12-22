# Z r5.4.1 正典合并准备计划与 superseded/索引声明模板（仅模板，本轮不执行）

**票**：#337 · 候选 Z r5.4.1 增量配套文件 · 纯计划/模板文档 · **本轮零执行：不生成 `z-canonical.md`、不改写任何历史文件、不标任何文件 superseded**
**裁决依据**：维护者 comment `7945988195`「正典形态裁决」——「本轮继续采用 r5.4 增量文件，不覆盖/改写 r5.1–r5.3 历史正文……待上述缺口修复并通过独立审计后，应将 r5.4 合并为新的唯一规范正文，并在索引中明确标记 r5.3 superseded」；Main 补充合并范围要求覆盖 r5.1/r5.2/r5.3/r5.4 增量文件并保留历史不删。
**硬时机门（G-MERGE）**：必须同时满足 ① 维护者组织的**独立对抗审计对 r5.4.1 出具 PASS**；② 维护者明确确认执行唯一规范正文合并。**任一条未满足，本文件全部指令与模板保持冻结未执行状态。** 本轮仅完成：章节映射设计、替换指令集**纯内存 dry-run 可应用性验证**、模板文案备好。

---

## §1. 合并目标与唯一性原则

- **合并产物**：`docs/audit/design/337-wake-protocol/z-canonical.md`（单一文件、自包含）。
- **唯一规范入口**：合并并标 superseded 后，`z-canonical.md` 是候选 Z 的**唯一规范正文**。所有旧 `z-candidate*`、`z-r52-*`、`z-r53-*`、`z-r54-*` 增量文件（含各自 for-issue 贴票副本）均降为**历史审计证据**。
- **正文 vs 修订元数据分离原则**：历史各稿包含大量「本稿修订了什么」「与裁决原文逐条对照」「旧术语映射表（原文照录）」「残留 grep 清单」「增量附注」——这些是**修订过程元数据**，若直接首尾拼接进 `z-canonical.md` 会把被废规则与现行规则并列。因此本计划采用**「先打补丁到工作稿 → 再按主题章节抽取有效正文拼装」**两步法，**禁止把 z-r5*.md 文件按顺序直接首尾 cat 拼接**。

---

## §2. 两步合并顺序与来源映射

### 步骤 A：在内存/临时工作副本上应用行级替换指令（不碰历史原文件）

- **指令集来源**：
  - `z-r541-1-spurious-discharge.md` §5：`SP-01`–`SP-16`（16 条，含 3/4 §3.4 的 `SP-13/15/16` 测试参数与格账替换）；
  - `z-r541-2-l3-catch.md` §6：`L3R-01`–`L3R-08`（8 条）；
  - `z-r541-3-consistency-and-index.md` §2：`CON-01`–`CON-09`（9 条）；
  - 本文件 §2.3 补丁痕迹清理指令：`CLN-01`–`CLN-02`（2 条）。
  - **汇总条数**：原始登记 **35 条**（16+8+9+2）。其中跨文件重复指令 3 组（`CON-01`=`SP-01`、`CON-04`=`SP-03` 同为整行删除、`CON-02`=`SP-04`），去重后 **32 个唯一起作用指令**；另外 `CON-05/06/07`（3 条，作用于 `z-r54-for-issue.md`）与 `L3R-06/07/08`（3 条，作用于 `z-r54-for-issue.md`）目标是旧贴票副本、**不作用于 `z-canonical.md` 的拼装源**（仅当维护者另要求同步刷新贴票副本时才对贴票副本单独执行）。故作用于**四份 r5.4 工作稿**的唯一条数 = **26 条**（实测脚本分组：2/4 工作稿 11 条、3/4 工作稿 9 条、4/4 工作稿 6 条，合计 26；分组核验见 §5.1）。
- **机械执行顺序规则**：
  1. 先复制 `docs/audit/design/337-wake-protocol/` 的四份 r5.4 工作稿到临时缓冲（**绝不改原文件**）。
  2. 按目标文件分组；同一 `(file, start_line)` 的多条指令去重（`CON` 优先，同为整行删除视为同一动作）。本批仅 3 处跨文件同位置重复，已验证去重安全。
  3. **组内按起始行号 `line` 严格降序应用**（防止先删前面的行导致后面指令的行号整体偏移——本批含整行删除 `2/4:20` 与两行替换 `3/4:74-75`，降序是硬性要求）。
  4. 每条应用前断言其匹配条件成立（整行全等 / 子串包含 / 行首前缀匹配），任一失败立即中止合并，不带错继续。

### 步骤 B：按规范章节顺序拼装 `z-canonical.md`

下表顺序即 `z-canonical.md` 的章序。每章从指定文件的**步骤 A 修正后文本**（或原 r5.1–r5.3 文件，见注明）抽取「规范段」，剔除列出的元数据/被废段：

| 新章序 | 章节名 | 规范正文来源（纳入段） | 明确剔除段（不进入规范正文；历史溯源见附录） |
|---|---|---|---|
| 0 | 文件头与效力声明 | §3.2 模板 B 生成的 `z-canonical.md` 头部 + 非硬实时/劳动力披露（r5.4 `1/4` §1.1 末两段） | 各历史稿头部「现码锚/编号纪律/待裁决」过程声明（统一改写为文件头的当前锚与效力段） |
| 1 | 协议基座：Gate、sticky token、角色与基础路径 | `z-candidate-role-separated.md`（r5.1）§2.1 Gate 保护域、§2.2 P1–P6 基础中未被 r5.2 修订的部分、§4.5a H-Z 原 lemma 的「接管即检查」句、§4.5c 交接矩阵；`z-r52-design.md` P1′/P2′/P2b/P3′ 框架中未被后续替换的部分 | r5.1 P6 未含 `backup` 的旧行（由 r5.2 P6′ 版本覆盖）；r5.1 旧公式上界句（B_obs 作为墙钟界的写法已由 r5.3 降格） |
| 2 | 角色账目与 E1–E3/D1–D4 规则、P1′/P2′/P2b/P4′/P5′/P6′ | `z-r52-design.md` §R5.2.0.1 表（E1–E3/D1–D4）、Gate 白名单与 M-R52 表（剔除含空堆 CAP 行）、§R5.2.0.3 的 P2′/P2b/P3′/P4′/P5′/P6′（P2b 空堆节拍行用 r5.3 R2 替换） | `z-r52-design.md` §R5.2.0.2（含空堆周期哨兵常量、旧 `d_b=None` 有界哨兵臂规则）、P1′ 三站点旧版（由 r5.3 四站点版取代）、P2b「空堆节拍/周期哨兵」段、§R5.2.2 中基于 B_duo 墙钟界的旧表述（口径取第 5 章） |
| 3 | 空堆规则、发布路径穷举与四站点通知 | `z-r53-1-empty-heap-park.md` §1.1 R1–R4、§1.2 发布路径表 P-A..P-G、§1.3 站点 4 修复条款（self-exclusion 规则指向第 7 章的完整证明） | §1.4 删除清单、§1.5 对照表；P-B 现码「不 notify」在 Z 下改四站点的叙述保留为规范通知义务，历史对比句可精简 |
| 4 | H1–H5 handshake 与 arm 三相生命周期 | `z-r53-2-arm-handshake.md` §2.1 H1–H5 与初选快径、§2.2 线性化点表、§2.4 通知资格（并入 r5.4 按相表）、§2.5 步骤 5 白名单、§2.6 M-R53 内存序表；**`z-r54-2-arm-lifecycle.md` 步骤 A 修正后**的 §2.1 三相表与图、§2.2 H1–H5 `[+]` 内嵌块、§2.3 Gate 身份定向论证、§2.4 B2/B3/B4→B6 映射（标题经 CLN-01 去补丁名） | **`z-r53-2` §2.3 旧「COMMITTED 唯一定义」与「Gate 瞬时读+未消费 token」判定式**（已被 r5.4 明确废除，严禁进规范正文！）；`z-r54-2` 中已删的旧 `接管补`（SP-03/CON-04）；2/4 §2.5 对照表 |
| 5 | 及时性合同、W 模型与实测报告规格 | `z-r54-1-timeout-contract.md` **§1.1 四句式合同全文**；`z-r53-3-bound-downgrade.md` §3.3 W-obs/W-duo 组成表与成立前提/排除项、§3.4 `observed_wall_clock_overshoot` 报告规格（有效性闸文字取 r5.4 §1.2 修正版：工程阈值=SLO 非理论保证）、§3.5 H-Z-r53 引理段 | `z-r53-3` §3.2 旧两句式、§3.1 术语映射表、§3.7 修订落点索引、§3.8 对照表；`z-r54-1` §1.2/§1.3/§1.5 修订过程表（§1.3 残留清单只留在历史归档，不进规范正文） |
| 6 | 状态矩阵（含 B6 与 SD）与并发场景证明 | `z-r53-4-dual-wake-matrix.md` §4.1 四轴（backup 扩 6 态 B1–B6 + SD 覆盖子窗标签）、§4.2 P-comp/P-uni 与 OV-S2/OV-S3、§4.4 记账表（四站点 ≤2）、§4.5 场景 1–5；`z-r54-3-timeout-discharged-matrix.md` **步骤 A 修正后**的 B6 行、B2/B3/B4/SD 补注、结论模板与五交错（**合并时把 §4.3 旧五列 B 表与 B6 行合成一张 6 列 B1–B6 统一大表**，消除两张分表） | r5.3 §4.3 表头与计数由 20 实格改为 **24 实格**（6 个 B 态 × 4 个 O 态 = 24 个 (O,B) 对）：S1 实格 = 24 × 4 PR = 96 格，S2/S3 规则展开 = 48 × 4 PR = 192 格，总展开格数由 240 改 **288**（`24×4 + 48×4 = 288`），正文写明「96 实格 + 192 规则展开」，禁留 20/240 旧数）；r5.4 `3/4` 的旧 60 格文字（SP-16 已换 84）与 §3.5 对照表 |
| 7 | self-exclusion 三身份与 L2/L3 死前交接控制流 | `z-r54-4-self-exclusion.md` **步骤 A 修正后**的 §4.1–§4.6（三身份表、N1–N9 含 L3R-04 新 N7、证伪条件）；`z-r541-2-l3-catch.md` **§1.3 `p6_prime_l3_safe` 规范、§2 覆盖表、§3 锁毒化/防递归/ABBA 论证、§4 控制流全文**（并入本章作正式小节，不再是外部引用） | `z-r54-4` §4.8 对照表、`z-r541-2` §1.1/§1.2 中关于「r5.4 曾写错」的过程陈述（规范正文直接写「L3 为新增控制流」事实，过程撤回记录放附录 D） |
| 8 | 测试与 mutation 规格（全部标未执行 ≠ PASS） | `z-r53-5-test-mutation.md` §5.1 边注入表（并入 τ0/τ0_sp）、§5.2 T-ZB2a/2b、§5.4 M-ZC-a..f 与 M-ZB 保留声明；`z-r54-3` §3.4 **经 SP-13/15/16 替换后**的 `wake_source` 三值与 84 格段及 `M-ZC-g`；`z-r541-1` §3 探针账/接缝与 **`M-ZC-h`**；`z-r541-2` §5 的 **`T-Z8b`/`T-Z8b-L3`/`M-Z8b-c`/`M-Z8b-L3-a/b/c`** 规格 | r5.3 `5/5` §5.7 对照表；各稿「未执行声明」重复句合并为章首统一硬声明一次（不得删纪律本身） |
| 9 | 对 #52/#109 与 rustdoc 的义务接口 | `z-r52-contract-amendment.md` 中未被 r5.3/r5.4 覆盖的 #52 Cancel 措辞（`O(1) cancel + bounded synchronization`）与 rustdoc 项（按 r5.3 §3.6-3 改为「四句式合同 + W 模型 + 空堆无限 park + 四站点通知」）、`z-r52-prereg-supplement.md` 未被 r5.3 §5.5 覆盖的 prereg 基础纪律 | `z-r52-contract-amendment.md` 原五条目 overshoot 公式与哨兵常量条目④⑤（r5.3 已废除） |
| 10 | UNVERIFIED 登记簿与验证纪律 | `z-r53-5-test-mutation.md` §5.6 表（含 U-ZB2/3/4/5/6 与 U-ZC-1 全部 **UNVERIFIED**，U-ZB1 标已随空堆规则删除）与纪律声明 | —（本表必须完整保留，不得省略） |
| 附录 D（非规范条款） | 历史裁决溯源与 supersede 关系索引 | 一句话级历史映射（如「原 COMMITTED 定义于 r5.4 废除改三相；r5.3 两句式于 r5.4 换四句式；L3 于 r5.4.1 明列为新增」）+ 指向各历史文件与 comment 编号 | 不放任何「原文照录」旧合同句或旧禁语段落进规范正文附录，避免 grep 审计把附录误判为活性残留 |

### 2.3 补丁痕迹清理指令（`CLN-01`–`CLN-02`，供步骤 A 机械执行）

| # | 文件:行 | 类型 | 原文（精确照录） | 替换后文 |
|---|---|---|---|---|
| **CLN-01** | `z-r54-2-arm-lifecycle.md`:94（§2.4 映射段标题） | 子串 | `**接管补：B2/B3/B4 各格到 B6 的显式映射段` | `**B2/B3/B4 各格到 B6 的显式映射段` |
| **CLN-02** | `z-r54-4-self-exclusion.md`:190（§4.7 B 行） | 子串 | `（含本接管补注的 pending 边界统一）` | `（三相边界统一：committed 含 H4 至 H5 进入点、pending 自 H5 进入点起）` |

> 补充：CLN-02 同一 :190 行后半部分若仍有 `§2.4 接管补` 字样（实测该行为 `§2.4 与 §2.4 接管补的 B2/B3/B4→B6 逐格映射`），在步骤 A 对该行追加第二处子串替换（同属 CLN-02 的行内合并替换，不另增编号）：子串原文 `` `§2.4 与 §2.4 接管补的 B2/B3/B4→B6 逐格映射` `` → `` `§2.4 及其 B2/B3/B4→B6 显式映射段` ``。另 `z-r54-1` 的 :45/:54 两条残留清单补注按第 5 章剔除规则不进入 `z-canonical.md`（残留清单位于历史工作稿，原样保留可查）。

---

## §3. superseded 标记模板（默认索引层标记，历史 `.md` 与历史 SHA 清单零字节改动）

### 3.1 为什么默认不改历史 `.md` 文件头

仓库已提交并受跟踪 `SHA256SUMS-r51`、`SHA256SUMS-r52`、`SHA256SUMS-r53`、`SHA256SUMS-r54`（`docs/audit/design/337-wake-protocol/`）。若向历史 `.md` 文件头插入 superseded 横幅，18 个文件的 SHA-256 全部改变 ⇒ 历史四份 SUMS 立即 `-c` 大面积失败，破坏历史审计可验证性。维护者裁决原话亦只要求「**在索引中明确标记 r5.3 superseded**」。故**默认采用纯索引层标记**：历史 `.md` 一个字节不动（历史四份 SUMS 继续 100% OK），superseded 关系完整记录在索引中、逐文件覆盖 **18/18** 件。

### 3.2 模板 A：写入 `MANIFEST.md` 的「唯一规范入口与 superseded 索引」段（执行时整块插入 MANIFEST 顶部，本轮不插入）

```markdown
## 唯一规范入口与历史版本状态（<MERGE_DATE> 生效；合并提交 <MERGE_COMMIT_SHA>）

- **候选 Z 唯一规范正文**：[`z-canonical.md`](./z-canonical.md)（r5.4.1 经独立对抗审计 PASS 后合并的唯一规范文本）。
- **规范引用规则**：自 <MERGE_COMMIT_SHA> 起，任何实现、测试、评审引用候选 Z 的协议规则一律以 `z-canonical.md` 章节号为准。下方状态为 `SUPERSEDED` 的文件**全部仅作历史审计证据保留，不再作为活性规范引用**；历史文件内容与对应 `SHA256SUMS-r51/r52/r53/r54` 清单均未改动，仍可 `-c` 逐字节复核。

| 历史文件 | 原代际/角色 | 状态 | 取代者 | 历史字节与 SHA 清单 |
|---|---|---|---|---|
| z-candidate-role-separated.md | r5.0/r5.1 基座 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS 原清单可验 |
| z-candidate.for-issue.md | r5.1 贴票副本 | SUPERSEDED | z-canonical.md | 未改动 |
| z-candidate-r51-for-issue.md | r5.1 贴票副本 | SUPERSEDED | z-canonical.md | 未改动 |
| z-r52-design.md | r5.2 设计增量 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r52 可验 |
| z-r52-contract-amendment.md | r5.2 合同增量 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r52 可验 |
| z-r52-prereg-supplement.md | r5.2 prereg 增量 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r52 可验 |
| z-r52-for-issue.md | r5.2 贴票副本 | SUPERSEDED | z-canonical.md | 未改动 |
| z-r53-1-empty-heap-park.md | r5.3 增量 1/5 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r53 可验 |
| z-r53-2-arm-handshake.md | r5.3 增量 2/5 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r53 可验 |
| z-r53-3-bound-downgrade.md | r5.3 增量 3/5 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r53 可验 |
| z-r53-4-dual-wake-matrix.md | r5.3 增量 4/5 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r53 可验 |
| z-r53-5-test-mutation.md | r5.3 增量 5/5 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r53 可验 |
| z-r53-for-issue.md | r5.3 贴票副本 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r53 可验 |
| z-r54-1-timeout-contract.md | r5.4 增量 1/4 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r54 可验 |
| z-r54-2-arm-lifecycle.md | r5.4 增量 2/4 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r54 可验 |
| z-r54-3-timeout-discharged-matrix.md | r5.4 增量 3/4 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r54 可验 |
| z-r54-4-self-exclusion.md | r5.4 增量 4/4 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r54 可验 |
| z-r54-for-issue.md | r5.4 贴票副本 | SUPERSEDED | z-canonical.md | 未改动，SHA256SUMS-r54 可验 |

> r5.4.1 增量文件（z-r541-1/2/3、z-r541-for-issue）作为 z-canonical.md 的直接修订来源一并在此登记：合并后其规范条款已全部并入 z-canonical.md，状态同为 SUPERSEDED（保留于目录作修订与审计轨迹）；r5.4.1 交付 SUMS（SHA256SUMS-r541）同样保持可验。
```

**覆盖核对**：上表显式列出 r5.1–r5.4 **18/18** 个 canonical `z-*.md` 文件 + 附注覆盖 r5.4.1 的 4 个工作稿（若连 `z-r541-for-issue.md` 也登记，执行时可在附注表一并列 5 行，总数 = 23 行；执行脚本断言 `grep -c 'SUPERSEDED' MANIFEST.md` 与表格行数一致，且全部文件名均真实存在于目录）。

### 3.3 模板 B：`z-canonical.md` 文件头效力声明模板

```markdown
# 候选 Z（Owner + Backup 双观察者 wake 协议）唯一规范正文（z-canonical）

**效力**：本文是候选 Z 的唯一规范正文，合并自 r5.1–r5.4 及 r5.4.1 全部增量（经维护者 r5.3/r5.4/r5.4.1 复核裁决修订，独立审计 PASS 后于 <MERGE_DATE>、提交 <MERGE_COMMIT_SHA> 合并生效）。
**supersede 声明**：`z-candidate-role-separated.md`、`z-r52-design.md`、`z-r52-contract-amendment.md`、`z-r52-prereg-supplement.md`、`z-r53-1..5-*.md`、`z-r54-1..4-*.md` 及全部 `z-*.for-issue.md`/`z-r52-for-issue.md`/`z-candidate-r51-for-issue.md`/`z-r53-for-issue.md`/`z-r54-for-issue.md` 与 `z-r541-*` 增量自本版本起全部 **SUPERSEDED**。历史文件不删不改，完整清单见 `MANIFEST.md`。
**验证状态诚实声明**：本文中的测试套件（T-ZB、T-Z8b-L3 等）与全部 mutation（M-ZB/M-ZC/M-Z8b-*）均为**验收规格，未因此次文档合并而执行或自动通过**；U-ZB2、U-ZB3、U-ZB4、U-ZB5、U-ZB6、U-ZC-1 维持 **UNVERIFIED**。L3 loop-step catch 为本方案新增控制流（现码仅 L2 :1270），在产品实现与测试落地并经审计核验前，本文不构成产品实现批准或性能批准；产品实现、#52/#109 合同改动与正式 benchmark 的授权仍以维护者显式裁决为准。
```

---

## §4. 索引声明文案模板（过渡期 vs 合并后）

1. **过渡期（本轮至审计 PASS 前；仅备文案，本轮不写入 MANIFEST）**：
   > 候选 Z 当前有效规范为「r5.3 增量（z-r53-1..5）+ r5.4 增量（z-r54-1..4）+ r5.4.1 增量（z-r541-1..3）」的定点修订叠加链；后序增量仅修订其明确列出的章节/句子，其余未修订处沿前序。r5.4 为当前最新一轮修订主体，r5.4.1 取代 r5.4 中与其冲突的三处口径（spurious 二源→三源、L3 现码读法撤回、pending 覆盖 H4 表行）。r5.1/r5.2 为历史基座（未被取代条款仍适用，见 `z-canonical-merge-plan` 映射）。**本链为过渡形态；待 r5.4.1 独立审计 PASS 后一次性合并为唯一规范正文 `z-canonical.md` 并标 superseded。**
2. **合并后（与 §3.2 模板 A 同批写入 `MANIFEST.md` 首行醒目的指针）**：
   > **唯一规范入口：[`z-canonical.md`](./z-canonical.md)。** r5.3、r5.4 及全部 r5.1–r5.4.1 增量均已 superseded（逐文件状态见下方登记表），历史正文与历史 SHA256SUMS 未改动、仅供审计追溯，禁止继续作为规范条款引用。
   （此行直接落实维护者点名的「在索引中明确标记 r5.3 superseded」，且覆盖 r5.1/r5.2/r5.4/r5.4.1 全族。）

---

## §5. 合并前 dry-run 实测记录与合并后验收门

### 5.1 本轮已做的纯内存 dry-run（未落盘任何合并文件）

- 解析 `SP`（16）+ `L3R`（8）+ `CON`（9）共 33 条表格指令，按 `(文件, 起始行)` 去重后得 30 个唯一起作用指令，在 canonical 四份 r5.4 文件的**内存行数组副本**上按行号严格降序模拟执行：**30/30 匹配断言全部通过、零异常退出**（未在磁盘写出 `z-canonical.md`）。
- 加入本文件 `CLN-01/02`（2 条，CLN-02 含同行第 2 处子串替换）后，对规范拼装源三份工作稿（2/4、3/4、4/4，不含不拼正文的 `for-issue`）的完整模拟结果：**26 条指令全部匹配断言通过；模拟文本中 `接管补` 与 `二因` 残留均为 0，`覆盖 H4（臂值计算）与 H5` 残留为 0**。
- dry-run 同时发现并已在计划中处理的事项：① `CON-04`/`SP-03` 原文前缀相同、替换后说明文字略异但动作同为整行删除 ⇒ 按「整行删除同动作去重」处理一次；② 删行与两行扩行并存 ⇒ 强制组内按起始行号降序执行；③ 旧工作稿中引用「本接管补注」的残句 ⇒ 由 `CLN-02` 一并清除。

### 5.2 合并后验收门（模板：全部通过才允许提交合并 commit）

1. `sha256sum -c SHA256SUMS-r51 && sha256sum -c SHA256SUMS-r52 && sha256sum -c SHA256SUMS-r53 && sha256sum -c SHA256SUMS-r54` 在 `docs/audit/design/337-wake-protocol/` 下 **全部 OK**（证明历史文件零字节改动）；r5.4.1 的 `SHA256SUMS-r541` 在对应归档目录 `-c` **全部 OK**。
2. 新建 `SHA256SUMS-canonical`（只含 `z-canonical.md`，LF，不含自身）`sha256sum -c` OK。
3. 机械 grep `z-canonical.md`：命中 `接管补` = 0、`返回穷尽二因` = 0、`覆盖 H4（臂值计算）` = 0、`不会跨过` = 0、`界内点火` = 0、`BACKUP_ARM_CAP` = 0（常量名零残留）；`UNVERIFIED` 六项编号 `U-ZB2/U-ZB3/U-ZB4/U-ZB5/U-ZB6/U-ZC-1` 全部在登记簿出现且同行状态为 `UNVERIFIED`。
4. `MANIFEST.md` superseded 表含 **r5.3 全部 6 件 + r5.1/r5.2/r5.4 共 12 件 = 18 件**文件名且状态为 `SUPERSEDED`；MANIFEST 顶部唯一规范指针指向 `z-canonical.md`；仓库内 `git diff` 显示历史 `z-*.md` 零 diff。
5. 提交与 push 须由 PM/维护者在审计 PASS 后按流程执行（本计划本身不授权 commit/push）。
