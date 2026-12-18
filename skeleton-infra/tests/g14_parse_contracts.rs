//! G14 解析端口词汇/契约测试（gh-290）：消费方视角钉端口形状语义不变量。
//! 每测对应一类源级变异判据：Object 换 HashMap/去重（保序+重复键测）、Int
//! 改型（i64 全域测）、Float 强制 Eq（NaN 非自反测）、SQL nth 偏移/空标识
//! 符被吞（fail-visible 测）、Markdown LIFO/闭合破坏（配对验证器测）、dyn
//! safety 破坏 / Send+Sync 强加（dyn 注入 + 裸错误类型测，变异=编译失败）。
//! G36 替身协议面归 `parse_mock_contracts.rs`（替身域），不在此重复；真实
//! 实现 profile 披露义务归未来实现票（票 #290 验收：每个真实实现提交）。

use skeleton::parse::{Json, JsonPort, MarkdownPort, MdEvent, MdTag, SqlDialectPort};

/// 裸错误类型：关联 `Err` 不强制 Display/Error/Send/Sync 的可执行证据——
/// 三端口玩具实现照常用它（变异：加这些 bound ⇒ 本文件编译失败）。Debug
/// 只是 unwrap 判据的诊断基线，不属票面禁加的 bound 集。
#[derive(Debug)]
struct BareErr;

struct ToyJson(Json);

impl JsonPort for ToyJson {
    type Err = BareErr;
    fn encode(&self, _value: &Json) -> Result<String, Self::Err> {
        Ok(String::new())
    }
    fn decode(&self, _text: &str) -> Result<Json, Self::Err> {
        Ok(self.0.clone())
    }
}

struct ToySql;

impl SqlDialectPort for ToySql {
    type Err = BareErr;
    fn quote_ident(&self, name: &str) -> Result<String, Self::Err> {
        if name.is_empty() {
            return Err(BareErr);
        }
        Ok(format!("\"{}\"", name.replace('"', "\"\"")))
    }
    fn placeholder(&self, nth: usize) -> Result<String, Self::Err> {
        if nth == 0 {
            return Err(BareErr);
        }
        Ok(format!("?{nth}"))
    }
}

struct ToyMd(Vec<MdEvent>);

impl MarkdownPort for ToyMd {
    type Err = BareErr;
    fn parse(&self, _src: &str) -> Result<Vec<MdEvent>, Self::Err> {
        Ok(self.0.clone())
    }
}

/// JSON Object 保序 + 重复键原样保留 + 相等比较对序敏感（变异：Vec→HashMap /
/// 去重 / 排序键 ⇒ 本测红）。
#[test]
fn json_object_preserves_order_and_duplicate_keys() {
    let value = Json::Object(vec![
        ("b".to_string(), Json::Int(1)),
        ("a".to_string(), Json::Int(2)),
        ("b".to_string(), Json::Int(3)),
    ]);
    let Json::Object(pairs) = &value else {
        panic!("构造形状");
    };
    assert_eq!(pairs.len(), 3, "重复键不得去重");
    assert_eq!(pairs[0].0, "b");
    assert_eq!(pairs[1].0, "a");
    assert_eq!(pairs[2].0, "b", "插入序保持");
    assert_eq!(pairs[2].1, Json::Int(3), "重复键两值都保留");
    let reordered = Json::Object(vec![
        ("a".to_string(), Json::Int(2)),
        ("b".to_string(), Json::Int(1)),
        ("b".to_string(), Json::Int(3)),
    ]);
    assert_ne!(value, reordered, "相等比较对键序敏感");
}

/// Float NaN 不等自身（PartialEq 非自反）——`Json` 停在 `PartialEq` 不升
/// `Eq` 的行为证据；整数与浮点不跨型相等。
#[test]
fn float_nan_is_not_equal_to_itself() {
    let nan = Json::Float(f64::NAN);
    assert_ne!(nan, nan, "NaN 非自反（Float(f64) 语义）");
    assert_eq!(Json::Float(1.5), Json::Float(1.5));
    assert_ne!(Json::Int(1), Json::Float(1.0));
}

/// Int 覆盖 i64 全域（含两界；变异：Int 换型 ⇒ 边界值红）。
#[test]
fn int_covers_full_i64_domain() {
    assert_eq!(Json::Int(i64::MIN), Json::Int(i64::MIN));
    assert_eq!(Json::Int(i64::MAX), Json::Int(i64::MAX));
    assert_ne!(Json::Int(-1), Json::Int(1));
}

/// `#[non_exhaustive]` 词表消费方必须带通配臂（编译期强制；运行时验证已知
/// 变体路由与通配兜底）。
#[test]
fn non_exhaustive_vocab_consumes_with_wildcard() {
    fn describe(event: &MdEvent) -> &'static str {
        match event {
            MdEvent::Enter(MdTag::Heading { .. }) => "heading",
            MdEvent::Enter(MdTag::Paragraph) => "paragraph",
            MdEvent::Exit(_) => "exit",
            MdEvent::Text(_) => "text",
            _ => "other",
        }
    }
    assert_eq!(
        describe(&MdEvent::Enter(MdTag::Heading { level: 2 })),
        "heading"
    );
    assert_eq!(describe(&MdEvent::Enter(MdTag::Paragraph)), "paragraph");
    assert_eq!(describe(&MdEvent::Exit(MdTag::Strong)), "exit");
    assert_eq!(describe(&MdEvent::Text("x".into())), "text");
}

/// 消费方栈重建验证 Enter/Exit 严格 LIFO 同值配对 + 返回时无未闭合 Enter；
/// 失配/未闭合构造可被断言器捕获（变异：LIFO/闭合保证破坏 ⇒ 验证器红）。
#[test]
fn markdown_lifo_pairing_verifier_accepts_valid_and_rejects_broken() {
    fn verify_lifo(events: &[MdEvent]) -> Result<(), &'static str> {
        let mut stack: Vec<&MdTag> = Vec::new();
        for event in events {
            match event {
                MdEvent::Enter(tag) => stack.push(tag),
                MdEvent::Exit(tag) => match stack.pop() {
                    Some(top) if top == tag => {}
                    _ => return Err("Exit 与栈顶 Enter 不同值（LIFO 失配）"),
                },
                _ => {}
            }
        }
        if stack.is_empty() {
            Ok(())
        } else {
            Err("返回时存在未闭合 Enter")
        }
    }
    let valid = vec![
        MdEvent::Enter(MdTag::Heading { level: 1 }),
        MdEvent::Text("t".into()),
        MdEvent::Exit(MdTag::Heading { level: 1 }),
        MdEvent::Enter(MdTag::Paragraph),
        MdEvent::Enter(MdTag::Strong),
        MdEvent::Text("b".into()),
        MdEvent::Exit(MdTag::Strong),
        MdEvent::Exit(MdTag::Paragraph),
    ];
    assert!(verify_lifo(&valid).is_ok());
    assert_eq!(ToyMd(valid.clone()).parse("#").unwrap(), valid);
    let mismatched = vec![
        MdEvent::Enter(MdTag::Paragraph),
        MdEvent::Enter(MdTag::Strong),
        MdEvent::Exit(MdTag::Paragraph),
    ];
    assert!(verify_lifo(&mismatched).is_err(), "同值失配必须可捕获");
    let unclosed = vec![MdEvent::Enter(MdTag::Paragraph), MdEvent::Text("x".into())];
    assert!(verify_lifo(&unclosed).is_err(), "未闭合 Enter 必须可捕获");
}

/// SQL 端口 fail-visible：空标识符 Err、nth==0 Err、nth≥1 Ok、引用字符双写
/// 转义（变异：nth 改 0 起 / 空 identifier 被接受 ⇒ 本测红）。
#[test]
fn sql_port_fail_visible_on_empty_ident_and_nth_zero() {
    assert!(ToySql.quote_ident("").is_err());
    assert_eq!(ToySql.quote_ident("order").unwrap(), "\"order\"");
    assert_eq!(ToySql.quote_ident("a\"b").unwrap(), "\"a\"\"b\"");
    assert!(ToySql.placeholder(0).is_err());
    assert_eq!(ToySql.placeholder(1).unwrap(), "?1");
    assert_eq!(ToySql.placeholder(9).unwrap(), "?9");
}

/// 三端口经 `&dyn` 端口对象注入（dyn-safe；变异：加泛型方法/async ⇒ 本文件
/// 编译失败），错误类型裸用无 bound。
#[test]
fn ports_inject_through_dyn_objects_with_bare_error_types() {
    let json: &dyn JsonPort<Err = BareErr> = &ToyJson(Json::Int(7));
    assert_eq!(json.decode("anything").unwrap(), Json::Int(7));
    assert!(json.encode(&Json::Null).unwrap().is_empty());
    let sql: &dyn SqlDialectPort<Err = BareErr> = &ToySql;
    assert!(sql.placeholder(0).is_err());
    let md: &dyn MarkdownPort<Err = BareErr> = &ToyMd(vec![]);
    assert!(md.parse("x").unwrap().is_empty());
}

/// 泛型消费方零错误 trait bound：`P::Err` 裸用（不 Display 不 Send）照常
/// 传播（变异：trait 强加 `Err: Display + Send + Sync` ⇒ 编译失败）。
#[test]
fn generic_consumer_needs_no_error_trait_bounds() {
    fn decode_round_trip<P: JsonPort>(port: &P, value: &Json) -> Result<Json, P::Err> {
        let _text = port.encode(value)?;
        port.decode("")
    }
    let decoded = decode_round_trip(&ToyJson(Json::Bool(true)), &Json::Bool(true));
    assert_eq!(decoded.unwrap(), Json::Bool(true));
}
