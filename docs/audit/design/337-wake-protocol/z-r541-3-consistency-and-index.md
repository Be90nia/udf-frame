# Z r5.4.1 增量 3/3：文档一致性直接修正（pending 自 H5 进入点起）与索引/合并衔接

**票**：#337 · 候选 Z r5.4.1 增量 · 纯设计文档 · **零产品码 / 零 benchmark / 本轮不改动 r5.1–r5.4 任何既有文件字节**
**裁决锚**：维护者 r5.4 复核裁决 comment `7945988195` §3（「请直接修正原表行，不要依靠后置补注解释相反定义。三相定义、生命周期图、H1–H5 注记、矩阵标签必须使用同一边界」）与正典形态裁决（本轮增量；独立审计通过后再合并唯一规范正文并标 superseded）+ PM 承诺 `7946249296` §3。
**现码锚**：`std-ext/src/scheduler.rs` @ `3ef40d9`（只读）。本稿行号锚 = `docs/audit/design/337-wake-protocol/` canonical r5.4 文件（@ `6d84a3d`；与 `verify/2026-12-22-wake-design/` 同名副本字节相同）。

---

## §1. 问题定性与直接修正原则

r5.4 `z-r54-2-arm-lifecycle.md` §2.1 原 `pending` 表行（:17）写「覆盖 H4（臂值计算）与 H5（park 睡中）全程／H3 出口 → H5 返回点」，而紧随其后的 `接管补`（:20）规定 H4 属 `phase=committed`、`pending` 从 H5 进入点开始。**规范定义行与补注互相矛盾**；此外 §2.2 注记 :58 仍写「`phase == pending` ⇒ 线程必处于 H3–H5 段」（H3–H4 实为 committed 段）。

**r5.4.1 修正方式**：通过 §2 给出的**精确「原文 → 替换后行」指令**直接改写定义行，并同步生命周期图、H1–H5 注记、H0 前置条件与矩阵标签，**整行删除旧 `接管补` 后置补注**，不留下「靠补注解释」的状态。本轮按裁决不改动 r5.4 文件，指令在将来审计 PASS 后的合并中一次性应用（与 `z-r541-canonical-merge-plan.md` 配套执行）。

**唯一边界常量（全文唯一真相）**：
- `phase = none`：本轮尚未提交（H1/H2 及 H3 复核失败重试中；初选快径 E1 CS 出口亦为此值，2/4 :63 原文正确不改）。
- `phase = committed`：**H3 CS 出口（arm 提交完成）→ H5 进入点之前**，**含 H4 零锁臂值计算**；矩阵标签 = **B3**（已提交未睡，含 H4）。
- `phase = pending`：**H5 进入点 → H5 返回点**，**只含 H5 睡中段，不含 H4**；矩阵标签 = **B4**（armed）。
- `phase = discharged`：**H5 返回点（醒后第一语句）→ 循环顶 LP-1 分派消化完成**（token / timeout / spurious 三源一律如此）；矩阵覆盖标签按源区分 = timeout 源 **B6**、spurious 源 **SD**（结论同 B6 格）、token 源 **B4-T 循环顶重检**。

---

## §2. 精确替换指令总表（原文 → 替换后行；编号 `CON-01`–`CON-09`）

格式规则：「整行」= 原文还原 `\|` 为 `|` 后须与目标行逐字符相等，整行替换；「子串」= 原文反引号内字符串包含于目标行，仅替换该子串；「整行删除（行首前缀定位）」= 目标行以指定反引号内前缀字符串（`\|` 还原）开头则整行删除。所有 `CON` 原文均已脚本对照 canonical 原文核验通过。

| # | 文件:行（节） | 类型 | 原文（精确照录） | 替换后文 |
|---|---|---|---|---|
| **CON-01** | `z-r54-2-arm-lifecycle.md`:17（§2.1 三相表 pending 行） | 整行 | \| **arm pending**（相位） \| committed ∧ 本轮 park 尚未返回——「返回」穷尽二因：token 消费 ∨ park_timeout 自然到期。覆盖 H4（臂值计算）与 H5（park 睡中）全程；H4 窗内 token 先达 ⇒ sticky 存续 ⇒ H5 立即返回 \| H3 出口 → H5 返回点 \| | \| **arm pending**（相位） \| committed ∧ 本轮 park 尚未返回——「返回」三因互斥穷尽：token 消费 ∨ park_timeout 自然到期 ∨ spurious return（不消费 token）；三相一律使本轮 arm discharged。本相位只覆盖 H5 睡中段（H4 属 committed 段）；H4 窗内 token 先达 ⇒ sticky 存续 ⇒ H5 立即返回 \| H5 进入点 → H5 返回点（矩阵 B4） \| |
| **CON-02** | `z-r54-2-arm-lifecycle.md`:25（§2.1 生命周期图首行） | 子串 | `none ──H3 全复核过──► committed ──进入 H5 park──► pending ──token 或 timeout 返回──► discharged` | `none ──H3 全复核过──► committed ──H5 进入点──► pending ──token / timeout / spurious 返回──► discharged` |
| **CON-03** | `z-r54-2-arm-lifecycle.md`:58（§2.2 H0 前置不变式注记） | 子串 | `phase == pending ⇒ 线程必处于 H3–H5 段，结构上不在循环顶 ⇒ H1 不可达` | `phase == pending ⇒ 线程必处于 H5 睡中段（H3–H4 属 committed 段，同样不在循环顶），结构上不在循环顶 ⇒ H1 不可达` |
| **CON-04** | `z-r54-2-arm-lifecycle.md`:20（§2.1 旧「接管补」附注段） | 整行删除（行首前缀定位） | [行首前缀] `> **接管补（pending 相位边界与 H4 归属的口径统一——只补注，原表行保留）**` | **整行删除**（本行解释的矛盾已随 CON-01 直接消除，旧后置补注由本修正取代并在合并时删除；删行产生的连续两个空行在合并时折叠为一个空行）。 |
| **CON-05** | `z-r54-for-issue.md`:53（r5.4 for-issue (2/5) pending 行） | 整行 | \| **arm pending**（相位） \| 本轮已提交且 park 尚未返回——返回穷尽二因：token 消费 ∨ park_timeout 自然到期。`phase=pending` 专指 **H5 睡中段**；H4 窗内 token 先达 ⇒ sticky 存续 ⇒ H5 立即返回 \| **H5 进入点 → H5 返回点**（对应矩阵 B4 `armed`） \| | \| **arm pending**（相位） \| 本轮已提交且 park 尚未返回——返回三因互斥穷尽：token 消费 ∨ park_timeout 自然到期 ∨ spurious return（spurious 不消费 token）；三者一律 discharged。`phase=pending` 专指 **H5 睡中段**（不含 H4，H4 属 `phase=committed` 段）；H4 窗内 token 先达 ⇒ sticky 存续 ⇒ H5 立即返回 \| **H5 进入点 → H5 返回点**（对应矩阵 B4 `armed`） \| |
| **CON-06** | `z-r54-for-issue.md`:54（r5.4 for-issue (2/5) discharged 行） | 子串 | `**本轮 park 已返回即 discharged——无论 token 消费还是 park_timeout 自然到期（timeout 返回零 token 消费也算）**` | `**本轮 park 已返回即 discharged——无论 token 消费、park_timeout 自然到期还是 spurious 虚假返回（timeout 返回零 token 消费也算；spurious 不消费 token、不伪装成 timeout）**` |
| **CON-07** | `z-r54-for-issue.md`:60（r5.4 for-issue (2/5) 生命周期图首行） | 子串 | `none ──H3 全复核过──► committed ──进入 H5──► pending ──token 或 timeout 返回──► discharged` | `none ──H3 全复核过──► committed ──H5 进入点──► pending ──token / timeout / spurious 返回──► discharged` |
| **CON-08** | `z-r54-2-arm-lifecycle.md`:16（§2.1 三相表 committed 行物理段列） | 子串 | `H3 CS 出口时刻置位` | `H3 CS 出口置位（相位区间：H3 出口 → H5 进入点，含 H4）` |
| **CON-09** | `z-r54-3-timeout-discharged-matrix.md`:37（§3.2 B3 补注行） | 子串 | `无 timeout 事件（未 park）；离场穷尽 {T, R, S, X}；B3→B6 直达边不存在。各格结论不变` | `覆盖含 H4 的 committed 段（未进 H5 无 park 返回事件）；B3→B6 直达边不存在。各格结论不变` |

> **跨文件同一指令去重映射（防重复替换失败）**：CON-01 与 `z-r541-1` 的 **SP-01** 原文、替换后文**完全相同**；CON-02 ≡ **SP-04**；CON-04 ≡ **SP-03**。合并执行器对同一目标 `(文件, 行号)` 的相同指令只应用一次（以 `CON` 主指令为准去重）。CON-05/06/07 作用于 `z-r54-for-issue.md`（贴票副本）：按合并计划 `z-canonical.md` 不从旧 for-issue 拼正文，这三条仅在维护者决定同步刷新 r5.4 贴票版时执行，不进入 `z-canonical.md` 拼装步骤（合并计划中显式区分两类目标文件）。

---

## §3. 合并后五处表述同边界终态核对表（审计直接按此核对）

合并唯一规范正文时，以下五处必须全部呈现同一个 H5 进入点边界（本表是审计核对基准，不是后置补丁）：

| 核对位置 | 合并后必须呈现的终态表述要点 | 由哪条指令保证 |
|---|---|---|
| ① 三相定义表 `committed` 行 | 事件标记在 H3 CS 出口置位，相位区间 `H3 出口 → H5 进入点，含 H4` | **CON-08**（替换后物理段列同时说明区间） |
| ② 三相定义表 `pending` 行 | 三因（token/timeout/spurious）一律 discharged；只覆盖 H5 睡中段（H4 属 committed 段）；物理段 `H5 进入点 → H5 返回点（矩阵 B4）` | **CON-01** |
| ③ 生命周期图首行 | `committed ──H5 进入点──► pending ──token / timeout / spurious 返回──► discharged` | **CON-02** |
| ④ H1–H5 注记与 H0 前置 | H4 行保持 `phase 仍 committed`；`phase←committed` 在 H3 CS 出口；`phase←pending` 在 H5 进入点；H0 前置 `pending ⇒ 必处于 H5 睡中段`；H5 调用走薄包装 `gate_park`（三源返回点 `phase←discharged`） | CON-03 + SP-05/06/07（1/3 文件）及 2/4 :45/:47/:49 原行（已正确保留） |
| ⑤ 矩阵标签（2/4 §2.3 表与 3/4 §3.1–§3.2） | `committed / B3（已提交未睡，含 H4）`、`pending / B4（H5 睡中）`；`discharged` 对应 B6（timeout 源）/ SD（spurious 源，结论同 B6 格）/ B4-T（token 源）；B3 补注明确「覆盖含 H4 的 committed 段」 | CON-09 + SP-08/09/10/11/12（1/3 文件）；2/4 §2.3 表 `committed / B3` 与 `pending / B4` 行原标签已正确 |

---

## §4. 正典合并与索引衔接（本轮不执行）

- **正典形态裁决执行声明**：本轮严格只交 `r5.4.1` 新增量文件，**不修改、不覆盖、不删除 `docs/audit/design/337-wake-protocol/` 或 `verify/2026-12-22-wake-design/` 下任何 r5.1–r5.4 既有文件**；本轮也不把任何文件标记为 superseded、不生成 `z-canonical.md`。
- **superseded 标记策略（保护历史 SHA256SUMS 零破坏）**：因 r5.1–r5.4 已有受跟踪的 `SHA256SUMS-r51/52/53/r54` 历史校验清单，若往历史 `.md` 文件头插横幅会导致这些历史 SHA 清单全部失效 ⇒ **默认只在索引层（`MANIFEST.md` / 唯一入口索引）逐文件标 `SUPERSEDED` 并指向 `z-canonical.md`，历史 `.md` 文件字节与历史 SHA256SUMS 均不改**。合并文件顺序、章节抽取映射、superseded 索引模板与索引声明文案见同目录 **`z-r541-canonical-merge-plan.md`**。
- **执行时机门**：仅在维护者对 r5.4.1 组织独立对抗审计并出具 **PASS**、且维护者明确确认合并后，方可按 `z-r541-canonical-merge-plan.md` 一次性生成 `z-canonical.md` 并更新索引。
