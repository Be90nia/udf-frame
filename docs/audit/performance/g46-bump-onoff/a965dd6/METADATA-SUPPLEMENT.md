# METADATA-SUPPLEMENT（审计方缺口补记 · 2026-12-20）

按独立验收意见（#333，2026-12-20T07:30）补齐「明确指出所有数据对应的源码 SHA、编译 profile/LTO、feature、target」中的缺项：

## target triple
**x86_64-pc-windows-msvc**（host 默认 target，未显式覆盖）
推导链：env.txt「OS: Microsoft Windows NT 10.0.26200.0 (win32)」+ rustc 1.96.0 host 默认 + artifacts/asm/g46bench_loops.s 全程引用 std `sys::alloc::windows::process_heap_alloc`（MSVC 工具链 std 面）。

## 其余元数据索引（均已在本包内，无需补）
- 源码 SHA / 工作树状态：`artifacts/env.txt` §冻结源（a965dd62b46ba88b780476bc8ce8bfd250ca73b4）
- 编译 profile/LTO：`artifacts/env.txt` §构建面（release 默认键，opt-level=3, lto=false, codegen-units=16——仓内无 [profile] 段，部署同构面）；prereg.md §调用边界与 profile
- feature：`artifacts/env.txt` §构建面（default-features=false, features=["memgov"]）；prereg.md §feature 面
- 工具链/主机/亲和/计时协议：`artifacts/env.txt` §工具链/§主机/§CPU 亲和策略/§计时批量协议

## SHA256SUMS 说明（重要）
源包 `SHA256SUMS` 中 `prereg.md` 条目**已失效**：prereg 在清单生成后 ~6 秒被修订（mtime 证据见 REPORT.md），源清单未随之重生成。本包提交时以 `SHA256SUMS.staged`（对 staged 现字节全量重算）为权威清单——staged 副本与源当前字节逐一致（非行尾/归一化差异），审计复验请以 `SHA256SUMS.staged` 为准。
