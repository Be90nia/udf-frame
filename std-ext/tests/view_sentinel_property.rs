//! G16 哨兵性质 oracle（gh-292 P1 / DAR G16-D2）：`input_changed=false` 必须
//! 证明该绑定投影与上一提交恒等——「input 覆盖实读」红线的可执行形式。
//!
//! 对拍语义：状态流是**连续链**（上一对的 s1 即下一对的 s0），与真实桥的
//! 哨兵记忆一致（哨兵记住的是上次应答过的输入）；oracle 逐对断言
//! 「false ⇒ project(i,s1) == project(i,s0)」。
//!
//! 本文件是**采用方测试义务模板**（框架无法自动证明，DAR 裁决原文）：
//! ①合规哨兵（比较全部实读字段）零违例，且随机流显式覆盖 false 臂；
//! ②缺省 true（无哨兵）恒安全；③**判别力臂**——漏读一个影响输出字段的
//! 哨兵（DAR 点名缺陷形态）必被 oracle 捕获。随机对拍用固定种子 LCG
//! （确定性回放，禁引入 rng 依赖）。
//!
//! panic 分层不在本文件：哨兵 panic 的收容（计数/毒化/fail-open）是 G38 桥
//! 行为，已有 `skeleton-infra/tests/view_bridge_test.rs` #152/#189 证据。

use skeleton::view::{BindingDecl, PayloadTag, ViewMap};
use std::cell::Cell;

/// 领域状态：两个字段都被投影消费（漏读任一即违例）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct App {
    count: u64,
    remaining: u64,
}

/// 视图词表：一绑定一变体（互斥状态禁布尔旗子纪律的微缩正例）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    Count(u64),
    Remaining(u64),
}

const BINDINGS: [BindingDecl; 2] = [
    BindingDecl {
        path: "/count",
        kind: PayloadTag(1),
    },
    BindingDecl {
        path: "/derived/remaining",
        kind: PayloadTag(2),
    },
];

/// 合规哨兵：逐绑定记住上次应答的输入，整体比较（首见 = 不确定 = true）。
struct FullSentinelMap {
    last_seen: [Cell<Option<App>>; 2],
}

impl FullSentinelMap {
    fn new() -> Self {
        Self {
            last_seen: [Cell::new(None), Cell::new(None)],
        }
    }
}

impl ViewMap<App> for FullSentinelMap {
    type View = View;

    fn bindings(&self) -> &[BindingDecl] {
        &BINDINGS
    }

    fn input_changed(&self, index: usize, state: &App) -> bool {
        let prev = self.last_seen[index].get();
        self.last_seen[index].set(Some(*state));
        prev != Some(*state)
    }

    fn project(&self, index: usize, state: &App) -> View {
        match index {
            0 => View::Count(state.count),
            _ => View::Remaining(state.remaining),
        }
    }
}

/// 缺陷哨兵（DAR 点名的实现方形态）：记忆完整状态、但只比较 `count`——
/// 漏报 `remaining` 变化 ⇒ 错报 false ⇒ 静默陈旧。
struct PartialSentinelMap {
    last_seen: [Cell<Option<App>>; 2],
}

impl PartialSentinelMap {
    fn new() -> Self {
        Self {
            last_seen: [Cell::new(None), Cell::new(None)],
        }
    }
}

impl ViewMap<App> for PartialSentinelMap {
    type View = View;

    fn bindings(&self) -> &[BindingDecl] {
        &BINDINGS
    }

    fn input_changed(&self, index: usize, state: &App) -> bool {
        let prev = self.last_seen[index].get();
        self.last_seen[index].set(Some(*state));
        match prev {
            Some(p) => p.count != state.count,
            None => true,
        }
    }

    fn project(&self, index: usize, state: &App) -> View {
        match index {
            0 => View::Count(state.count),
            _ => View::Remaining(state.remaining),
        }
    }
}

/// 无哨兵（缺省 true）对照臂：契约保守侧。
struct NoSentinelMap;

impl ViewMap<App> for NoSentinelMap {
    type View = View;

    fn bindings(&self) -> &[BindingDecl] {
        &BINDINGS
    }

    fn project(&self, index: usize, state: &App) -> View {
        match index {
            0 => View::Count(state.count),
            _ => View::Remaining(state.remaining),
        }
    }
}

/// DAR G16-D2 oracle：对每条绑定，若哨兵对 s1 报 false，则 project(i,s1)
/// 必须与上一提交 project(i,s0) 恒等。返回违例数（>0 = 哨兵违约）。
fn sentinel_equivalence_violations<M: ViewMap<App>>(map: &M, s0: &App, s1: &App) -> usize {
    let mut violations = 0;
    for i in 0..map.bindings().len() {
        let committed = map.project(i, s0);
        if !map.input_changed(i, s1) && map.project(i, s1) != committed {
            violations += 1;
        }
    }
    violations
}

/// 固定种子 LCG：确定性、无依赖、可回放。
struct Lcg(u64);

impl Lcg {
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }

    fn next_state(&mut self) -> App {
        App {
            count: self.next_u64(),
            remaining: self.next_u64(),
        }
    }
}

/// ① 合规哨兵：连续状态链随机对拍零违例；重复状态段显式覆盖 false 臂
/// （证明 oracle 真的走过「false ⇒ 投影恒等」检查，不是空转）。
#[test]
fn honest_sentinel_false_implies_project_equals_last_commit() {
    let mut rng = Lcg(0x292);
    let map = FullSentinelMap::new();
    let mut prev = rng.next_state();
    let mut false_arms = 0;
    for _ in 0..500 {
        // 交替注入「不变状态」（哨兵必判 false，投影必须与上提交恒等）
        // 与「全新状态」（哨兵判 true，oracle 不检查）。
        let next = if rng.next_u64().is_multiple_of(2) {
            false_arms += 1;
            prev
        } else {
            rng.next_state()
        };
        assert_eq!(
            sentinel_equivalence_violations(&map, &prev, &next),
            0,
            "合规哨兵不得违例"
        );
        prev = next;
    }
    assert!(
        false_arms > 0,
        "夹具自检：随机流必须覆盖 false 臂（全 true 的对拍 = oracle 空转）"
    );
}

/// ② 缺省 true（无哨兵）：保守臂恒零违例（误报仅性能损失语义）。
#[test]
fn default_true_sentinel_never_violates_equivalence() {
    let mut rng = Lcg(0x293);
    let map = NoSentinelMap;
    let mut prev = rng.next_state();
    for _ in 0..100 {
        let next = rng.next_state();
        assert_eq!(sentinel_equivalence_violations(&map, &prev, &next), 0);
        prev = next;
    }
}

/// ③ 判别力臂：状态链上 `count` 恒定、`remaining` 逐拍变化——只比较
/// `count` 的哨兵错报 false，必被 oracle 捕获（证明 oracle 杀得死
/// 「漏报字段变化 ⇒ 静默陈旧」类缺陷）。
#[test]
fn partial_sentinel_missing_field_is_caught_by_oracle() {
    let mut rng = Lcg(0x294);
    let map = PartialSentinelMap::new();
    let mut prev = rng.next_state();
    let mut total_violations = 0usize;
    for _ in 0..500 {
        // 哨兵盲区对拍：count 不变（哨兵判 false）而 remaining 变（投影必变）。
        let next = App {
            count: prev.count,
            remaining: prev.remaining ^ (rng.next_u64() | 1),
        };
        total_violations += sentinel_equivalence_violations(&map, &prev, &next);
        prev = next;
    }
    assert!(
        total_violations > 0,
        "oracle 必须捕获漏报字段变化的哨兵（判别力缺失 = oracle 无效）"
    );
}
