#![cfg(feature = "json")]
//! G25-D4/D7 Value 语义钉死（默认 serde_json feature 面）：重复键 last-wins、
//! 对象顺序=默认 Map 排序（`preserve_order` feature unification 的 tripwire）、
//! 数字按默认 feature 语义（`arbitrary_precision`/`float_roundtrip` tripwire）、
//! owned Value 与输入缓冲生命周期独立（无借用面 API——scorecard 的
//! 「借用面生命周期测试薄」按 G25-D7 改述为 Value semantics gap）。

mod value_semantics {
    use std_ext::json::{JsonMode, decode_slice, decode_str};

    #[test]
    fn duplicate_keys_last_wins() {
        // serde_json Map 插入语义=后写覆盖（首个键值不保留）；与本域 strip 无关，
        // 纯底座行为——漂移即底库/feature 变化信号
        let v = decode_str(r#"{"k":1,"k":2}"#, JsonMode::Strict).unwrap();
        assert_eq!(v["k"], 2, "重复键必须 last-wins");
        let v = decode_str(r#"{"outer":{"x":1,"x":2}}"#, JsonMode::Tolerant).unwrap();
        assert_eq!(v["outer"]["x"], 2, "嵌套对象重复键同 last-wins");
    }

    #[test]
    fn object_order_is_default_sorted_map() {
        // 默认 BTreeMap：迭代序=键排序。`preserve_order` 被 feature unification
        // 打开时本测试变红——那正是 G25-D4 feature audit 要拦的构建面漂移
        let v = decode_str(r#"{"b":1,"a":2,"c":3}"#, JsonMode::Strict).unwrap();
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            ["a", "b", "c"],
            "默认 Map 排序语义漂移（preserve_order?）"
        );
    }

    #[test]
    fn number_semantics_follow_default_feature_set() {
        let v = decode_str("18446744073709551615", JsonMode::Strict).unwrap();
        assert_eq!(v.as_u64(), Some(u64::MAX), "u64 上限内保持精确整数");
        let v = decode_str("18446744073709551616", JsonMode::Strict).unwrap();
        assert_eq!(
            v.as_u64(),
            None,
            "u64 上限外回退浮点（arbitrary_precision 开启会改变此语义）"
        );
        assert!((v.as_f64().unwrap() - 1.8446744073709552e19).abs() < 1e3);
        let v = decode_str("-9223372036854775808", JsonMode::Strict).unwrap();
        assert_eq!(v.as_i64(), Some(i64::MIN));
        let v = decode_str("0.1", JsonMode::Strict).unwrap();
        assert_eq!(
            v.as_f64(),
            Some(0.1),
            "默认 f64 语义（float_roundtrip 开启会改变解析细节）"
        );
    }

    #[test]
    fn value_outlives_input_buffer() {
        // owned Value：输入缓冲 drop 后内容仍可读——返回值与输入生命周期独立
        //（G25-D7：没有 borrowed API，不虚构借用生命周期测试）
        let v = {
            let input = r#"{"s":"日本語 /*x*/"}"#.to_string();
            decode_str(&input, JsonMode::Tolerant).unwrap()
        }; // input String 在此 drop
        assert_eq!(v["s"], "日本語 /*x*/");

        let v = {
            let bytes = br#"{"n":42}"#.to_vec();
            decode_slice(&bytes, JsonMode::Strict).unwrap()
        }; // Vec<u8> 在此 drop
        assert_eq!(v["n"], 42);
    }
}
