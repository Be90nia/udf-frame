//! G06（#282 D06-1/D06-3/D06-4/D06-5）冻结面：有界恢复批协议、快照与动作
//! 前缀的绑定契约、append/flush/apply 统一事务协议。
//!
//! [`JournalPort::restore`] 把恢复数据量绑定成
//! 内存中完整动作列表（[`Restore::FromInitial`](crate::Restore::FromInitial)
//! / [`Restore::FromSnapshot`](crate::Restore::FromSnapshot) 携带
//! `Vec<A>`）：长寿命账本/低频快照下恢复峰值内存随剩余动作数线性增长，
//! 通用消费者无法增量读取。实现层的惰性 `Replay` 不消除该约束——端口
//! 仍全量收集成 `Vec`。
//!
//! 本模块在**不破坏现有 Vec API**的前提下冻结有界恢复批协议，并一并冻结
//! 快照前缀绑定与提交协议的统一解释。
//!
//! # 冻结决策一：恢复 API 选 batch cursor（D06-1）
//!
//! 候选对照（冻结依据，详表见 #282 设计证据）：
//!
//! 1. Vec + GAT 惰性流：表达力最强，但 opener 非 dyn-safe 且消费方自行批
//!    合并，泛型面最贵；
//! 2. visitor/回调批协议：完全 dyn-safe，但 CPS 传染调用侧、无法跨调用
//!    暂停续读；
//! 3. 有界 policy（动作数/字节上限 + typed 超限错）：改动最小，但只是上限
//!    保护，大账本恢复仍是全量物化，不冒充流式；
//! 4. **batch cursor（选定）**：GAT 关联类型 opener（非 dyn-safe，取舍同
//!    [`crate::Store`] 的 `subscribe`——出现真实需求前不预付装箱）+
//!    dyn-compatible 游标面（[`RestoreCursor`]）。消费方按批控内存（峰值 ≈
//!    头部状态 + 单批动作），可暂停续读，Vec API 原样保留、存量零迁移。
//!
//! 选定方案的语义契约见 [`BoundedRestore`] 与 [`RestoreCursor`]；**契约层
//! 的批上界是条数界**：`A` 无尺寸度量面（零依赖纪律），字节预算由实现方
//! 内部缓冲策略承载并在其文档声明，本端口不假装提供字节上限。恢复资源
//! 模型（1k/10k/100k/1M 梯度、首条延迟、峰值内存）由 #276 配对实验独立
//! 举证。
//!
//! # 冻结决策二：快照绑定 = 严格串行前缀不变量（D06-3）
//!
//! 单写者串行前提下（[`crate::JournalPort`] 契约⑤），冻结以下不变量：
//!
//! 1. [`crate::JournalPort::persist_snapshot`] 的入参 `state` 必须对应当前
//!    writer 已 `append` 且 `flush(Ok)` 的动作流某前缀 `P`（推荐调用序：
//!    append… → flush Ok → persist_snapshot；参考实现即此序）。
//! 2. 快照提交点 = `persist_snapshot` 返回 `Ok`（此刻快照已过实现持久化
//!    边界）。
//! 3. `persist_snapshot` `Err` ⇒ 旧快照必须原样可用（替换失败保留旧版，
//!    禁损毁既有快照）。
//! 4. 快照已写入但其后 `flush` `Err` ⇒ 提交歧义：以重开账本后 `restore`
//!    的实际返回为唯一裁决面——实现要么保证快照行未过边界（旧快照遮蔽），
//!    要么保证替换原子；调用方不做投机推断。
//! 5. 恢复头部与批次的绑定：[`RestoreHead::Snapshot`] 之后的批次必须恰为
//!    `P` 的后继（无重复、无缺漏）；state/delta 错配 = 实现违约。
//!
//! **不引入公开 watermark token**：串行前缀不变量已把「快照代表哪个前缀」
//! 钉死在协议层；token 只在有跨后端消费方证明后再加（0.1 冻结为不加）。
//!
//! # 冻结决策三：恢复元数据 receipt 0.1 不加（D06-5）
//!
//! 判据「只加入跨后端通用且有消费方的字段」未满足：恢复位置语义由
//! [`RestoreHead`] + 批次序承载；checkpoint 序号/tail repair/跳过计数等
//! 诊断细节归实现层审计面。禁把 JSONL 行号、文件路径等实现专有信息泄漏
//! 进契约层。
//!
//! # 冻结决策四：append / flush / apply 统一事务协议（D06-4）
//!
//! | 调用序窗口 | 可见结果 | 恢复 / 重试责任 |
//! |---|---|---|
//! | `append` `Err` | 未接受：禁 apply（参考实现零副作用；通用后端的部分写入可能性必须由实现文档声明） | 调用方重试；后端声明非原子 append 时，重试前先重开 restore 对账 |
//! | `append` `Ok` → `flush` `Err` | **提交歧义**（indeterminate）：该 action 可能已部分或全部持久 | 本进程禁 apply；崩溃恢复路径以 restore 实际返回前缀为准重放；重试幂等责任在动作词表（上层） |
//! | `flush` `Ok` → apply 前 crash | 已持久、未应用 | 重启后 restore 重放该前缀（重放经同一装配的 Store 逐条 dispatch，派生 Emit 照常再生） |
//! | `flush` `Ok` → apply panic | 账本领先于内存态 | 同上：恢复路径重放；进程内处置归实现层 Store 契约 |
//! | 任意边界 process crash | 已过持久化边界的前缀可恢复（档位见 `journal_durability`） | restore 重放整段未应用前缀 |
//! | 重放期派生 Emit | 内存再生 | **禁 append 回账本**（账本只承载入口动作流，回写 = 重复计账）——恢复装配层责任 |
//! | 重试 / 幂等 | 本端口不提供去重 id | 动作词表设计归上层调用方（与 G01 派生动作再生、G05 typed 终局面协同） |
//!
//! 错误分类速查：可重试（容量/暂态 IO，实现文档声明）→ 调用方退避重试；
//! 不可重试（corrupt/格式违约）→ fail-visible 上抛；indeterminate（上表
//! 提交歧义窗口）→ 以 restore 裁决；unsupported（无持久位）→
//! [`crate::FlushUnsupported`]；resource limit（批上界）→ 本协议条数界由
//! 调用方自控，无隐式上限。

use crate::JournalPort;

/// 有界恢复的头部三态（与 [`crate::Restore`] 的三态一一对应，但**不携带动作**：
/// 动作经 [`RestoreCursor`] 分批供给）。
///
/// `#[non_exhaustive]` 留演进位（纪律同 [`crate::Restore`]）。下游穷尽 match 被
/// 编译期拒绝（doctest 即下游 crate 视角编译验证）：
///
/// ```compile_fail
/// use skeleton::journal_restore::RestoreHead;
/// fn describe(head: RestoreHead<u8>) -> &'static str {
///     match head {
///         RestoreHead::Empty => "empty",
///         RestoreHead::Initial => "initial",
///         RestoreHead::Snapshot(_) => "snapshot",
///     } // ERROR E0004: non-exhaustive patterns，`_` 臂缺失
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RestoreHead<S> {
    /// 空账本：取 [`crate::Reducer::initial`]，零 apply（对应 `Restore::Empty`）。
    Empty,
    /// 无快照：自 initial 起按序 apply 后续全部批次（对应 `Restore::FromInitial`）。
    Initial,
    /// 有快照：自快照态起按序 apply 后续全部批次（对应 `Restore::FromSnapshot`）。
    /// 快照绑定串行前缀不变量（模块文档「冻结决策二」）——本态之后的批次
    /// 必须恰为该前缀的后继。
    Snapshot(S),
}

/// 批恢复游标协议（dyn-compatible）：动作流的有界顺序读面。
///
/// 语义契约（实现必须兑现）：
///
/// 1. **顺序单遍**：批次按账本序供给，逐条不重复、不缺漏；已消费批次
///    不可重读（续读语义 = 顺序前进，无 rewind）。
/// 2. **有界**：`Ok(Some(batch))` 内 `1 <= batch.len() <= max_actions`；
///    末尾不足额时返回剩余全部（短批合法，且仅短批之后可为 `None`）。
/// 3. **耗尽**：动作流取尽后恒返回 `Ok(None)`（幂等；`None` 之后再调用
///    不得 `Err`）。
/// 4. **错误即失效**：`Err` = fail-visible；**游标随即失效**——无跨错误
///    续读承诺（解码进度可能停在批中间），续读必须重开
///    [`BoundedRestore::restore_cursor`] 并以重开后实际返回对账。
/// 5. **`max_actions == 0` = 编程错误**：实现必须 panic（fail-visible），
///    不静默折算成 1。
/// 6. **资源释放 = Drop**（RAII）：无显式 close；提前丢弃游标即释放后端
///    读侧资源。
///
/// # Examples
///
/// ```
/// use skeleton::journal_restore::{BoundedRestore, RestoreCursor, RestoreHead, RestoreOpen};
/// use skeleton::{JournalPort, Restore};
/// use core::convert::Infallible;
///
/// /// 内存账本：快照绑定动作前缀（串行前缀不变量的最小可兑现形状）。
/// struct MemJournal {
///     actions: Vec<String>,
///     snapshot: Option<(u64, usize)>, // (快照态, 绑定前缀长度)
/// }
///
/// impl JournalPort<String> for MemJournal {
///     type State = u64;
///     type Err = Infallible;
///     fn append(&mut self, action: &String) -> Result<(), Infallible> {
///         self.actions.push(action.clone());
///         Ok(())
///     }
///     fn flush(&mut self) -> Result<(), Infallible> {
///         Ok(())
///     }
///     fn persist_snapshot(&mut self, state: &u64) -> Result<(), Infallible> {
///         self.snapshot = Some((*state, self.actions.len()));
///         Ok(())
///     }
///     fn restore(&self) -> Result<Restore<String, u64>, Infallible> {
///         // Vec API 原样保留（批协议是加法面，不破坏存量）。
///         match &self.snapshot {
///             Some((s, n)) => Ok(Restore::FromSnapshot(*s, self.actions[*n..].to_vec())),
///             None if self.actions.is_empty() => Ok(Restore::Empty),
///             None => Ok(Restore::FromInitial(self.actions.clone())),
///         }
///     }
/// }
///
/// struct MemCursor<'j> {
///     tail: &'j [String],
///     pos: usize,
/// }
///
/// impl RestoreCursor<String> for MemCursor<'_> {
///     type Err = Infallible;
///     fn next_batch(&mut self, max_actions: usize) -> Result<Option<Vec<String>>, Infallible> {
///         assert!(max_actions >= 1, "max_actions == 0 is a caller bug");
///         if self.pos >= self.tail.len() {
///             return Ok(None);
///         }
///         let end = (self.pos + max_actions).min(self.tail.len());
///         let batch = self.tail[self.pos..end].to_vec();
///         self.pos = end;
///         Ok(Some(batch))
///     }
/// }
///
/// impl BoundedRestore<String> for MemJournal {
///     type Cursor<'c> = MemCursor<'c> where Self: 'c;
///     fn restore_cursor(&self) -> Result<RestoreOpen<'_, String, Self>, Infallible> {
///         let head = match &self.snapshot {
///             Some((s, _)) => RestoreHead::Snapshot(*s),
///             None if self.actions.is_empty() => RestoreHead::Empty,
///             None => RestoreHead::Initial,
///         };
///         let head_len = self.snapshot.as_ref().map_or(0, |(_, n)| *n);
///         Ok(RestoreOpen {
///             head,
///             cursor: MemCursor {
///                 tail: &self.actions[head_len..],
///                 pos: 0,
///             },
///         })
///     }
/// }
///
/// let mut j = MemJournal { actions: Vec::new(), snapshot: None };
/// for k in 0..5 {
///     j.append(&k.to_string()).unwrap();
/// }
/// let RestoreOpen { head, mut cursor } = j.restore_cursor().unwrap();
/// assert_eq!(head, RestoreHead::Initial);
/// assert_eq!(j.restore().unwrap(), Restore::FromInitial(vec![
///     "0".into(), "1".into(), "2".into(), "3".into(), "4".into(),
/// ]));
/// assert_eq!(
///     cursor.next_batch(2).unwrap().unwrap(),
///     vec!["0".to_string(), "1".to_string()]
/// );
/// assert_eq!(
///     cursor.next_batch(2).unwrap().unwrap(),
///     vec!["2".to_string(), "3".to_string()]
/// );
/// assert_eq!(cursor.next_batch(2).unwrap().unwrap(), vec!["4".to_string()]); // 短批
/// assert_eq!(cursor.next_batch(2).unwrap(), None); // 耗尽幂等
/// ```
pub trait RestoreCursor<A> {
    /// 恢复失败类型（与宿主 [`JournalPort::Err`]
    /// 同族；实现方定义）。
    type Err;
    /// 取下一批（`1..=max_actions` 条，账本序）；`None` = 动作流耗尽。
    /// 语义契约见类型文档。
    fn next_batch(&mut self, max_actions: usize) -> Result<Option<Vec<A>>, Self::Err>;
}

/// 已打开的恢复会话（[`BoundedRestore::restore_cursor`] 的产物）：头部三态
/// 与批次游标绑定同一前缀口径——头部声明播种位，游标供给其后的增量批次。
pub struct RestoreOpen<'j, A, J: BoundedRestore<A> + ?Sized + 'j> {
    /// 恢复头部（调用方据此播种 initial / 快照态；串行前缀不变量见模块
    /// 文档「冻结决策二」）。
    pub head: RestoreHead<J::State>,
    /// 增量批次游标（协议见 [`RestoreCursor`]）。
    pub cursor: J::Cursor<'j>,
}

/// 有界恢复端口（issue#282 D06-1 冻结协议；[`crate::JournalPort`] 的加法
/// 扩展，存量实现零迁移）。
///
/// 关联 GAT `Cursor<'c>` 使游标可由实现方持有借用电的读侧资源（文件句柄/
/// 解码器），生命周期由实现方决定；本契约只约束 [`RestoreCursor`] 协议。
/// opener trait 因 GAT **非 dyn-safe**（取舍见模块文档冻结决策一）；游标
/// trait 自身 dyn-compatible（`dyn RestoreCursor<A, Err = E>` 可用）。
///
/// 快照头部与批次的绑定受串行前缀不变量约束（模块文档「冻结决策二」）：
/// 实现违反「`Snapshot(S)` 之后批次恰为前缀后继」即违约。
pub trait BoundedRestore<A>: JournalPort<A> {
    /// 批恢复游标（生命周期与借用语义由实现方决定）。
    type Cursor<'c>: RestoreCursor<A, Err = Self::Err>
    where
        Self: 'c;
    /// 打开恢复会话：头部三态（[`RestoreOpen::head`]，调用方据此播种
    /// initial / 快照态）+ 增量批次游标（[`RestoreOpen::cursor`]）。
    /// `Err` = fail-visible（打开失败零资源残留）。
    fn restore_cursor(&self) -> Result<RestoreOpen<'_, A, Self>, Self::Err>;
}
