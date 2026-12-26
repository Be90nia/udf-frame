# -*- coding: utf-8 -*-
import subprocess, re

REPO = r"E:/Projcet/udf-frame"

def run(cmd):
    return subprocess.run(cmd, cwd=REPO, capture_output=True, text=True, encoding="utf-8", errors="replace")

def bd_comment(tid, filepath):
    r = run(["bd", "comment", tid, "--file", filepath])
    print(tid, "comment rc=", r.returncode, (r.stdout or r.stderr)[:120])

# ---------- 1) bd 评论（--file 形式） ----------
body_njo4 = """Phase 3 `C×P×B` 2³ 全因子复验完成（正式，预注册 sha256 9da2a618 先冻结后采数，10 cell 全 clean 零污染，L3 停止规则 12/12 有效对 ×2）。

分层独立裁决（报告 reports/2026-12-26-phase3-factorial.md）：
- **P 本类池：不要启用**（真实消费 L1/L2 全 NO_DIFF；L3 紧预算下 C0P1B0 4.50×/3.97× S_SLOWER 容量碎片化灾难）。
- **B Tiered 保底：仅紧预算争抢 + 单共享池启用**（L3 dropped_overflow 0.42× S_FASTER、稀疏类 p95 0.64×/0.80× S_FASTER；代价 makespan 1.45×/1.30× S_SLOWER 如实报；L4 固定成本 NO_DIFF；L3 最优臂 C0P0B1 0.866 S_FASTER）。
- **C 类盆：维持非默认**（本 Phase 通用混载 NO_DIFF 点估计微负；S5 负对照 W4 1.063/W16 1.192 显著回退阈 1.02；启用面仍限定 Phase 2 v2 证明的专用场景）。
- 交互项全 NO_DIFF——三层叠加无明确增量。
- 关闭态纯净度成立：全关臂为基线，关闭臂非 L3 格全 NO_DIFF。

至此本票统辖的统一计划全部相位落地：Phase 0 池侧回退修复、Phase 1a TieredByteBudget、Phase 2 v2 复验 Acceptance PASS、Phase 3 全因子（本评论）、ADP-A shadow 已合（开销在 3% 预算内）、ADP-B 依离线仿真与全因子数据搁置。五层最终产品口径见报告 §三。（本票已随 Phase 3 完成关闭，关闭理由含裁决摘要。）"""

open(r"E:/Projcet/udf-frame/verify/_ph3_njo4.md", "w", encoding="utf-8", newline="\n").write(body_njo4)
bd_comment("udf-frame-njo4", r"E:/Projcet/udf-frame/verify/_ph3_njo4.md")

body_d9cb = """Phase 3 全因子（正式采数，预注册冻结）C 层结论补充：通用真实消费混载 L1/L2 C 主效应全 NO_DIFF（点估计 1.0–3.4% 微负）；S5 无类局部性负对照含真实池借还形态下 W4 1.063 / W16 1.192 显著回退（预注册阈 CI_low>1.02）——类盆维持非默认、启用面限定专用场景（洪泛公平/多类优先级），与 Phase 2 v2 公平保护数据互补。交互项 C×P/C×B/C×P×B 全 NO_DIFF。报告 reports/2026-12-26-phase3-factorial.md。"""
open(r"E:/Projcet/udf-frame/verify/_ph3_d9cb.md", "w", encoding="utf-8", newline="\n").write(body_d9cb)
bd_comment("udf-frame-d9cb", r"E:/Projcet/udf-frame/verify/_ph3_d9cb.md")

# ---------- 2) #344 状态表 PATCH（先看真实格式） ----------
r = run(["gh", "issue", "view", "344", "--json", "body", "-q", ".body"])
body = r.stdout
lines = [l for l in body.splitlines() if "Phase 3" in l and "|" in l]
print("344 phase3 lines:", lines[:3])
if lines:
    old = lines[0]
    new = "| Phase 3 | ✅ **已完成**：全因子 8 臂×5 负载正式采数（预注册冻结，全 clean），分层裁决= P 不启用 / B 仅紧预算争抢+单池 / C 非默认（S5 负对照确认），交互全 NO_DIFF → [报告](https://github.com/Be90nia/udf-frame/blob/main/reports/2026-12-26-phase3-factorial.md) |"
    body = body.replace(old, new, 1)
    p = r"E:/Projcet/udf-frame/verify/_ph3_body.md"
    open(p, "w", encoding="utf-8", newline="\n").write(body)
    r2 = run(["gh", "issue", "edit", "344", "--body-file", p])
    print("344 patch rc=", r2.returncode, (r2.stdout or r2.stderr)[:120])

# ---------- 3) #344 结果评论 ----------
comment = """## Phase 3 `C×P×B` 2³ 全因子复验完成（正式）

按 §3.3 权威口径执行：预注册先冻结（sha256 `9da2a618…`）后采数，基线 `69927f9`，机器独占窗口，10 cell（5 负载 × W∈{16,4}）× 8 臂平衡轮转 **全部 clean 轮零污染**，L3 停止规则 12/12 有效对 ×2 达标，守恒与 `held<=total` 硬断言全绿。完整报告：[`reports/2026-12-26-phase3-factorial.md`](https://github.com/Be90nia/udf-frame/blob/main/reports/2026-12-26-phase3-factorial.md)。

### 分层独立裁决（按预注册，禁止全开默认栈）

| 层 | 实测 | 产品建议 |
|---|---|---|
| **P** 本类池 | 真实消费四格全 NO_DIFF；L3 紧预算 C0P1B0 **4.50×/3.97× S_SLOWER** | **不要启用**（§3.1 不为凑数强推条款兑现） |
| **B** Tiered 保底 | L3：dropped_overflow **0.42×**、稀疏类 p95 **0.64×/0.80×**（S_FASTER）；代价 makespan **1.45×/1.30×**（S_SLOWER，如实报）；L4 固定成本 NO_DIFF | **仅紧预算争抢 + 单共享池**（L3 最优臂 `C0P0B1` 0.866 S_FASTER） |
| **C** 类盆 | L1/L2 全 NO_DIFF；S5 负对照 W4 **1.063** / W16 **1.192** 显著回退（阈 1.02）；L4_W16 轻载 1.21–1.42× | **维持非默认**，启用面限定专用场景（洪泛公平/多类优先级） |
| 交互项 | C×P/C×B/C×P×B 全 NO_DIFF | 三层叠加无明确增量 |

### 要点

1. **L3 赢家形态是「单共享池 + Tiered 账本」**：保底护尾延不拆池；按类拆池把紧预算碎片化（4–13× 恶化）。
2. **B 的吞吐代价真实**：极端争抢格排空 1.30–1.45×——保险丝不是油门（与小内存 PoC 同向）。
3. **C 再次确认非默认**：含真实池借还的 S5 形态回退大于 12-24 PoC 读数（负载构造不同、方向一致）；默认 FIFO 结论加固。
4. **关闭态纯净度成立**：关闭臂非 L3 格全 NO_DIFF，opt-in 零成本承诺全因子验证通过。

至此 gh-344 统一计划全部相位（0/1a/2/3 + ADP-A shadow）落地；ADP-B 按离线仿真与本因子数据继续搁置。bd 双账本已同步（`njo4` 关闭、`d9cb` 补充 C 层结论）。"""
p = r"E:/Projcet/udf-frame/verify/_ph3_comment.md"
open(p, "w", encoding="utf-8", newline="\n").write(comment)
r = run(["gh", "issue", "comment", "344", "--body-file", p])
print("344 comment rc=", r.returncode, (r.stdout or r.stderr)[:200])
print("ALL-DONE")
