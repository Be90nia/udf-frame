//! ADR-0011 §2.2 / issue#235 全链预算 —— #239 边界专项（裁定 (a)+(i)）。
//!
//! 裁定口径：
//! - 当前宏是**二元**组合（`compose.rs` 的 `combine!` / `combine_into!`），同一父级
//!   多个 sibling 的形状用户表达不出来；本文件的 harness 直接调用生产
//!   staging/lease 协议（`SinkLease` + `EffectBuf`），只验证协议性质，
//!   **不**声称宏层 API 支持多子件。
//! - A 持有全部剩余额度的租约期间，B **不得**取得可写额度（现有互斥语义，
//!   不改成部分借额度/可重入）。

use std::sync::{Arc, Mutex};

use skeleton::{BridgedInto, Effect, EffectBuf, Infallible, SinkLease, StagingEffectSink};

type E = Effect<(), Infallible>;

fn emit() -> E {
    Effect::Emit(())
}

fn buf(cap: Option<usize>) -> EffectBuf<(), Infallible> {
    let mut b = EffectBuf::new();
    b.set_staging_cap(cap);
    b
}

/// A 持有租约期间 B 不得取得额度；A 释放后额度归还，B 可继续写满预算。
#[test]
fn b_cannot_borrow_while_a_holds_lease() {
    let mut root = buf(Some(3));
    root.push(emit()); // 已用 1，剩 2
    assert_eq!(root.remaining_limit(), Some(2));

    let mut a = SinkLease::all(&mut root);
    assert_eq!(a.capacity(), Some(2), "A 借走全部剩余额度");

    {
        // A 持有期间，B 从同一父 sink 借额度：只能拿到 0。
        let b = SinkLease::all(a.sink());
        assert_eq!(b.capacity(), Some(0), "A 持有租约时 B 不得取得额度");

        let mut child = buf(b.capacity()); // Some(0) = 精确零额度
        child.push(emit());
        assert!(child.overflowed(), "零额度子缓冲写一条即被拒");
        assert_eq!(child.len(), 0, "被拒条目不得入缓冲");
    }

    a.release_unused(0);
    drop(a); // RAII 归还全部 credits

    assert_eq!(root.remaining_limit(), Some(2), "A 释放后额度归还");

    let mut b = SinkLease::all(&mut root);
    assert_eq!(b.capacity(), Some(2));
    let mut child = buf(b.capacity());
    child.push(emit());
    child.push(emit());
    assert!(!child.overflowed());
    assert_eq!(child.len(), 2);
    b.release_unused(child.len());
    b.drain_map(&mut child, |e, sink| sink.push(e));
    drop(b);

    assert_eq!(root.len(), 3, "父 1 + 子 2 = 预算 3");
    assert!(!root.overflowed());
}

/// #239·1b：`push_batch` 部分提交后继续写入——硬界不破、额度续转、复位后可用。
#[test]
fn push_batch_partial_commit_keeps_hard_bound() {
    let mut b = buf(Some(5));
    b.push_batch((0..8).map(|_| emit()));
    assert_eq!(b.len(), 5, "只接受前 5 条");
    assert!(b.overflowed());
    assert_eq!(b.remaining_limit(), Some(0));

    // 续写：单条与批量都被拒，条数不破。
    b.push(emit());
    b.push_batch((0..3).map(|_| emit()));
    assert_eq!(b.len(), 5, "溢出后任何续写都不得突破硬界");
    assert!(b.overflowed());

    // 溢出后的租约：借不到额度。
    {
        let lease = SinkLease::all(&mut b);
        assert_eq!(lease.capacity(), Some(0));
    }

    // 复位后额度续转：上限不漂、可再写满。
    b.clear();
    b.set_staging_cap(Some(5));
    b.push_batch((0..3).map(|_| emit()));
    assert_eq!(b.len(), 3);
    assert!(!b.overflowed());
    assert_eq!(b.remaining_limit(), Some(2));
}

// ---- 多 sibling harness（测试专用，用户构造不出同样形状）----
#[derive(Clone)]
enum RootAct {
    /// 兄弟 A 产出的效果条数。
    A(u8),
    /// 兄弟 B 产出的效果条数。
    B(u8),
}

#[derive(Clone)]
struct RootState {
    a: u64,
    b: u64,
}

#[derive(Debug, Clone, Copy)]
struct Obs {
    sibling: char,
    /// 租约借到的额度（`None` = 不限）。
    granted: Option<usize>,
    /// 兄弟缓冲仍存活条数（staging 中）。
    live: usize,
    /// 兄弟开始 staging 前父缓冲已有条数。
    parent_len_before: usize,
}

/// 测试专用：同一父件下的两个 sibling 子件，各自带一条 staging 分支。
/// 直接调用生产租约协议；`budget` 是父段条数预算 B。
struct TwoSiblings {
    budget: usize,
    obs: Arc<Mutex<Vec<Obs>>>,
}

impl TwoSiblings {
    fn new(budget: usize) -> Self {
        Self {
            budget,
            obs: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn record(&self, o: Obs) {
        self.obs.lock().unwrap().push(o);
    }

    fn observations(&self) -> Vec<Obs> {
        self.obs.lock().unwrap().clone()
    }
}

/// 框架视角 harness（#279 案乙）：直调生产租约协议的类型挂强世界桥接
/// [`BridgedInto`]（受控 sink 上才有额度读数与租借）。
impl BridgedInto for TwoSiblings {
    type State = RootState;
    type Action = RootAct;
    type Op = Infallible;

    fn reduce_into<S>(&self, state: &RootState, action: RootAct, out: &mut S) -> RootState
    where
        S: StagingEffectSink<Effect<RootAct, Infallible>>,
    {
        let (sibling, n, act_id) = match action {
            RootAct::A(n) => ('A', n, RootAct::A(1)),
            RootAct::B(n) => ('B', n, RootAct::B(1)),
        };
        let parent_len_before = match out.remaining() {
            Some(r) => self.budget.saturating_sub(r),
            None => 0,
        };
        {
            // 每个 sibling 一条 staging 分支：真实租约 → 子缓冲 → 归还 → 转交。
            let mut lease = SinkLease::all(out);
            let mut child: EffectBuf<RootAct, Infallible> = EffectBuf::new();
            child.set_staging_cap(lease.capacity());
            for _ in 0..n {
                child.push(Effect::Emit(act_id.clone()));
            }
            // live staging 观测（回执式记录，供测试断言「全链 ≤ B」）。
            self.record(Obs {
                sibling,
                granted: lease.capacity(),
                live: child.len(),
                parent_len_before,
            });
            lease.release_unused(child.len());
            lease.drain_map(&mut child, |e, sink| sink.push(e));
        }
        let mut next = state.clone();
        match sibling {
            'A' => next.a += u64::from(n),
            _ => next.b += u64::from(n),
        }
        next
    }
}

/// 全链 live staging ≤ 预算；继承与回收按现有协议；超额沿父链传播。
#[test]
fn multi_sibling_harness_whole_chain_budget() {
    let h = TwoSiblings::new(3);
    let mut out: EffectBuf<RootAct, Infallible> = EffectBuf::new();
    out.set_staging_cap(Some(3));
    let st = RootState { a: 0, b: 0 };

    // 兄弟 A：额度全给（3），只发 2 条。
    let st = h.reduce_into(&st, RootAct::A(2), &mut out);
    assert_eq!(out.len(), 2);
    assert!(!out.overflowed());
    assert_eq!(out.remaining_limit(), Some(1), "回收后父链只剩 1 额度");

    // 兄弟 B：只剩 1 额度，请求 2 条 ⇒ 只收 1 条，超额沿父链传播。
    let _st = h.reduce_into(&st, RootAct::B(2), &mut out);
    assert_eq!(out.len(), 3, "父 2 + B 收下的 1 条 = 预算 3");
    assert!(out.overflowed(), "子缓冲溢出必须沿父链传播（整段拒绝信号）");

    let obs = h.observations();
    assert_eq!(obs.len(), 2, "两个 sibling 各一条 staging 分支");

    // 继承：每个 sibling 借到的额度 ≤ 父链开始时的剩余额度。
    for o in &obs {
        let parent_remaining = 3 - o.parent_len_before;
        assert!(
            o.granted.is_none_or(|g| g <= parent_remaining),
            "sibling {} 继承额度 {:?} 超过父链剩余 {}",
            o.sibling,
            o.granted,
            parent_remaining
        );
        // 全链 live staging 上限：父已存 + 兄弟存活 ≤ B。
        assert!(
            o.parent_len_before + o.live <= 3,
            "全链 live staging 越界：{} + {} > 3",
            o.parent_len_before,
            o.live
        );
    }
    assert_eq!(obs[0].granted, Some(3));
    assert_eq!(obs[1].granted, Some(1), "B 继承 A 用剩后的额度");
    assert_eq!(obs[1].live, 1, "B 只收下 1 条（剩余额度 1）");
}
