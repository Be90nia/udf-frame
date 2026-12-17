//! G10（#286）整改钉子：property test——随机 insert/merge/clone 序列对照 Vec 参考模型
//! （票面「正确性与 API」条：唯一键 + 顺序规则），外加三个确定性边界：空字符串
//! 字段名、merge 空 bag、与自体克隆 merge。skeleton 契约层零依赖纪律：RNG 自写
//! （xorshift64*），种子固定 → 失败可复现，不引第三方。

use skeleton::fields::{FieldBag, FieldValue};
use std::collections::HashSet;

/// xorshift64*：确定性随机源（种子固定，失败可复现）。
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }
}

/// 字段名池（`&'static str` 契约面：名字是编译期常量；含空名与重名候选键）。
const NAMES: [&str; 8] = ["a", "b", "c", "peer.id", "dur", "cnt", "", "dup-key"];

/// 值池：Int/Bool/Count/Str/有限 Float。NaN 不入池——它破坏 PartialEq 参考比对
/// （NaN ≠ NaN），其语义已由 `fields_sensitive.rs` 专项钉死。
fn value_from(rng: &mut Rng) -> FieldValue {
    match rng.below(5) {
        0 => FieldValue::Int(rng.below(1000) as i64 - 500),
        1 => FieldValue::Bool(rng.below(2) == 0),
        2 => FieldValue::Count(rng.below(10_000)),
        3 => FieldValue::Str(format!("v{}", rng.below(100))),
        _ => FieldValue::Float(rng.below(1000) as f64 / 8.0),
    }
}

/// 参考模型操作：同名 last-wins 原位覆盖、新键按序追加（与 FieldBag 契约逐字对表）。
fn model_insert(
    model: &mut Vec<(&'static str, FieldValue)>,
    name: &'static str,
    value: FieldValue,
) {
    match model.iter_mut().find(|(n, _)| *n == name) {
        Some(slot) => slot.1 = value,
        None => model.push((name, value)),
    }
}

fn model_merge(model: &mut Vec<(&'static str, FieldValue)>, other: &[(&'static str, FieldValue)]) {
    for (name, value) in other {
        model_insert(model, name, value.clone());
    }
}

/// bag 与参考模型逐项对表：条目数一致 + 名字顺序一致 + 值相等 + bag 恒无重名。
fn assert_bag_matches_model(bag: &FieldBag, model: &[(&'static str, FieldValue)]) {
    let items: Vec<_> = bag.iter().collect();
    assert_eq!(items.len(), model.len(), "条目数漂移");
    for (i, &(name, value)) in items.iter().enumerate() {
        assert_eq!(name, model[i].0, "顺序漂移 @ {i}");
        assert_eq!(value, &model[i].1, "值漂移 @ {i} ({name})");
    }
    let names: HashSet<_> = items.iter().map(|(n, _)| *n).collect();
    assert_eq!(names.len(), items.len(), "bag 出现重名（唯一键不变量破坏）");
}

/// 随机 insert/merge/clone 序列（4 种子 × 400 拍）对照 Vec 参考模型：
/// 唯一键、插入序、覆盖原位、merge 追加序、clone 隔离全在同一条随机流里钉死。
#[test]
fn random_insert_merge_clone_matches_vec_reference_model() {
    for seed in [0x9E37_79B9_u64, 0xDEAD_BEEF, 0x1234_5678, 0x00C0_FFEE] {
        let mut rng = Rng(seed);
        let mut bag = FieldBag::new();
        let mut model: Vec<(&'static str, FieldValue)> = Vec::new();
        // merge 源：独立演化的一对（bag + model），键池与主 bag 重叠以覆盖「相同键不同来源」
        let mut src_bag = FieldBag::new();
        let mut src_model: Vec<(&'static str, FieldValue)> = Vec::new();

        for _ in 0..400 {
            match rng.below(10) {
                0..=6 => {
                    let name = NAMES[rng.below(NAMES.len() as u64) as usize];
                    let value = value_from(&mut rng);
                    bag.insert(name, value.clone());
                    model_insert(&mut model, name, value);
                }
                7..=8 => {
                    for _ in 0..=rng.below(2) {
                        let name = NAMES[rng.below(NAMES.len() as u64) as usize];
                        let value = value_from(&mut rng);
                        src_bag.insert(name, value.clone());
                        model_insert(&mut src_model, name, value);
                    }
                    bag.merge(&src_bag);
                    model_merge(&mut model, &src_model);
                }
                _ => {
                    // clone 隔离：clone 后对副本写（共享在飞 → 触发 COW 分离），
                    // 原对与克隆对各自对照各自模型
                    let mut clone_bag = bag.clone();
                    let mut clone_model = model.clone();
                    let name = NAMES[rng.below(NAMES.len() as u64) as usize];
                    let value = value_from(&mut rng);
                    clone_bag.insert(name, value.clone());
                    model_insert(&mut clone_model, name, value);
                    assert_bag_matches_model(&bag, &model);
                    assert_bag_matches_model(&clone_bag, &clone_model);
                }
            }
            assert_bag_matches_model(&bag, &model);
        }
    }
}

/// 空字符串字段名是合法透明键：往返无损，无特殊分支（票面「字段名空字符串」条）。
#[test]
fn empty_field_name_roundtrips_as_opaque_key() {
    let mut bag = FieldBag::new();
    bag.insert("", FieldValue::Int(7));
    assert_eq!(bag.get(""), Some(&FieldValue::Int(7)));
    assert_eq!(bag.iter().collect::<Vec<_>>(), [("", &FieldValue::Int(7))]);
    bag.insert("", FieldValue::Count(1)); // 空名同样走 last-wins 原位覆盖
    assert_eq!(bag.len(), 1);
    assert_eq!(bag.get(""), Some(&FieldValue::Count(1)));
}

/// merge 空 bag 是 no-op：双方长度与顺序都不动（票面「merge 空 bag」条）。
#[test]
fn merge_empty_bag_is_noop() {
    let mut bag = FieldBag::new();
    bag.insert("a", FieldValue::Int(1));
    bag.insert("b", FieldValue::Str(String::from("x")));
    let before: Vec<(&'static str, FieldValue)> = bag.iter().map(|(n, v)| (n, v.clone())).collect();
    bag.merge(&FieldBag::new());
    assert_eq!(
        bag.iter().map(|(n, v)| (n, v.clone())).collect::<Vec<_>>(),
        before
    );
    let mut empty = FieldBag::new();
    empty.merge(&bag);
    assert_eq!(
        empty
            .iter()
            .map(|(n, v)| (n, v.clone()))
            .collect::<Vec<_>>(),
        before,
        "空 self 合入非空 other：逐项承接"
    );
    assert_eq!(
        bag.iter().map(|(n, v)| (n, v.clone())).collect::<Vec<_>>(),
        before,
        "other（bag）不被改动"
    );
}

/// 与自体克隆 merge = no-op（键集相同 ⇒ 全覆盖不追加；票面「自 merge 约束」条；
/// `merge(&mut self, &self)` 被借用规则禁止，自体经克隆表达）。
#[test]
fn merge_with_own_clone_is_noop() {
    let mut bag = FieldBag::new();
    bag.insert("a", FieldValue::Int(1));
    bag.insert("b", FieldValue::Str(String::from("x")));
    let snapshot = bag.clone();
    bag.merge(&snapshot);
    assert_eq!(bag.len(), 2);
    assert_eq!(
        bag.iter().collect::<Vec<_>>(),
        snapshot.iter().collect::<Vec<_>>()
    );
}
