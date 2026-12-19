//! #335 B1（G16 视图契约）：`ViewMap` 三方法语义在 skeleton 契约层的直测。
//!
//! 背景（docs/audit/phase2/G01-G16-skeleton.md §G16⑦）：G16 的消费证据在
//! infra/跨语言面（view_region_wire/scan、golden 差分、MountError 装配拒绝
//! `view_bridge_test.rs`），skeleton 侧此前只有词表/常量编译面（doctest）——
//! `bindings` 序 = 投影入参序、`input_changed` 缺省恒真（无哨兵）、覆写哨兵
//! 的可表达性、以及「一绑定一变体」词表的穷尽 match 消费形态，均无直接测试。
//! 本文件补 skeleton 侧半边；装配期拒绝（根指针/重复/前缀冲突）在 infra
//! `mount`（typed 拒绝），不属契约层可测对象。

use skeleton::view::{BindingDecl, PayloadTag, ViewMap};

/// 「一绑定一变体」状态词表正例形状（view.rs 词表纪律）：互斥/异形载荷落在
/// 不同变体上，消费方按变体穷尽 match（漏臂 = E0004，加变体即爆）。
#[derive(Clone, PartialEq, Debug)]
enum View {
    Label(&'static str),
    Count(u64),
}

struct ListView {
    decls: Vec<BindingDecl>,
}

impl ViewMap<u64> for ListView {
    type View = View;

    fn bindings(&self) -> &[BindingDecl] {
        &self.decls
    }

    // 哨兵按绑定声明初值实读 state：本 toy 语义 = 「count 绑定（index 1）在
    // state 超过 100 才算变更」。缺省实现被另一玩具（DefaultSentinel）覆盖。
    fn input_changed(&self, index: usize, state: &u64) -> bool {
        match index {
            0 => false, // label 绑定是常量投影：声明后不变 ⇒ 恒 false（哨兵可表达）
            _ => *state > 100,
        }
    }

    fn project(&self, index: usize, state: &u64) -> View {
        match self.decls[index].path {
            "/label" => View::Label("todos"),
            _ => View::Count(*state),
        }
    }
}

/// 缺省哨兵玩具：不覆写 `input_changed` ⇒ 恒 true（无哨兵 = 每拍全投影）。
struct DefaultSentinel {
    decls: Vec<BindingDecl>,
}

impl ViewMap<u64> for DefaultSentinel {
    type View = View;

    fn bindings(&self) -> &[BindingDecl] {
        &self.decls
    }

    fn project(&self, index: usize, state: &u64) -> View {
        let _ = index;
        View::Count(*state)
    }
}

fn decls() -> Vec<BindingDecl> {
    vec![
        BindingDecl {
            path: "/label",
            kind: PayloadTag(1),
        },
        BindingDecl {
            path: "/count",
            kind: PayloadTag(1),
        },
    ]
}

/// 契约：`bindings` 返回序 = `project(index)` / `input_changed(index)` 的入参序
/// （view.rs trait 文档，#104/#222 §2.1）。变异判据：project 按 index 出值，
/// 与 bindings()[index].path 逐位对应——乱序/改名即红。
#[test]
fn bindings_order_is_projection_index_order() {
    let view = ListView { decls: decls() };
    for (index, decl) in view.bindings().iter().enumerate() {
        match (index, view.project(index, &0), decl.path) {
            (0, View::Label(label), "/label") => assert_eq!(label, "todos"),
            (1, View::Count(count), "/count") => assert_eq!(count, 0),
            (other, seen, path) => panic!("投影序错位：index {other} → {seen:?}，声明 {path}"),
        }
    }
}

/// 契约：`input_changed` 缺省 true = 无哨兵（升级可选、语义不翻面——漏报是
/// 静默陈旧违约，缺省恒真只是放弃记忆化，永远安全）。变异判据：缺省实现若
/// 改为按 index 报 false，无哨兵语义被翻面，本测红。
#[test]
fn input_changed_defaults_to_true_without_sentinel() {
    let view = DefaultSentinel { decls: decls() };
    assert!(view.input_changed(0, &0));
    assert!(view.input_changed(1, &0));
}

/// 契约：哨兵可表达「逐绑定 false ⇒ 机器跳过该绑定的投影与比较」——
/// 常量投影恒 false、变化绑定按 state 实读报告（覆盖实读红线：toy 哨兵读
/// state 本身，不读缓存）。变异判据：若 trait 侧删掉覆写口（改为终值 true），
/// 本测无法区分两绑定而红。
#[test]
fn per_binding_sentinel_reports_only_changed_indices() {
    let view = ListView { decls: decls() };
    assert!(!view.input_changed(0, &1_000), "常量绑定恒不变");
    assert!(!view.input_changed(1, &100), "阈值内未变更");
    assert!(view.input_changed(1, &101), "跨阈值即变更");
}

/// 契约：`View` 是采用方状态词表（非数据传输结构），消费方按变体穷尽 match
/// 编码（漏臂 = E0004）。本测以无通配臂的穷尽 match 消费两变体——若采用方
/// 把互斥状态塞进载荷 bool 旗子（词表躲进载荷反例），穷尽 match 形状不成立，
/// 该消费形态即不可写（纪律的机器面）。
#[test]
fn view_vocabulary_is_exhaustively_matched_variant_per_binding() {
    let view = ListView { decls: decls() };
    let projected = [view.project(0, &7), view.project(1, &7)];
    let rendered: Vec<u64> = projected
        .into_iter()
        .map(|v| match v {
            View::Label(_) => 0, // label 非计数载荷：编码器按变体裁决
            View::Count(count) => count,
        })
        .collect();
    assert_eq!(rendered, [0, 7]);
}

/// 契约：`BindingDecl` / `PayloadTag` 是纯值类型（Copy + 相等比较，声明后只加
/// 不改——路径是生产方发布的协议常量，UI 只读消费）。derive 收缩即红（防漂移）。
#[test]
fn binding_decl_and_tag_are_pure_value_types() {
    fn require_pure_value<T: Copy + PartialEq + Eq + core::fmt::Debug>() {}
    require_pure_value::<BindingDecl>();
    require_pure_value::<PayloadTag>();

    let decl = BindingDecl {
        path: "/label",
        kind: PayloadTag(1),
    };
    let copied = decl; // Copy：按值传递不移动所有权
    assert_eq!(decl.path, copied.path);
    assert_eq!(decl.kind, copied.kind);
}
