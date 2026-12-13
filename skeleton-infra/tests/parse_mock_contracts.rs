#![cfg(feature = "testing")]
//! G36 解析测试替身专项面（GH #267 批次 A）：`skeleton_infra::parse_mock` 的
//! 独立证据文件。
//!
//! 审计（docs/audit/seven-dim-gap-index.md §G36 Test）：此前无专项测试文件
//!（evidence-missing(test)：覆盖=doctest+组合测试间接）。src 内联 6 测钉单线程
//! 直调面；本文件钉**协议面**——内联未覆盖的四类：
//!
//! 1. 注入形状：三替身经 `&dyn` 端口对象与泛型采用方两种形状可注入（与三端口
//!    形状 1:1 的消费面证据）；
//! 2. 跨线程共享：端口方法全 `&self` + `Mutex` 内部可变 ⇒ `Arc` 共享下并发
//!    调用每步恰耗一个脚本步、记录面全量留痕（无丢步无重放）；
//! 3. 毒锁 fail-fast：调用内 panic（脚本耗尽）→ 实例整体报废，后续调用按
//!    `runtime::lock` 纪律 panic（禁静默回退到「新脚本照常出队」的假健康态）；
//! 4. 耗尽 panic 面全表：三替身全部端口方法的 panic 消息点名各自脚本队列；
//!    记录面=拥有快照（后继调用不改先前快照）、双队列互不串线。
//!
//! 判别力：耗尽消息断言逐方法点名；毒锁断言在「push 了新脚本」的诱惑下仍要求
//! panic（替身若吞毒锁继续跑必红）。红→绿证据见本票回执（期望翻转变异；
//! src 禁碰，源级变异矩阵归共因①票）。

use skeleton::parse::{Json, JsonPort, MarkdownPort, MdEvent, MdTag, SqlDialectPort};
use skeleton_infra::parse_mock::{MockJson, MockMarkdown, MockParseError, MockSqlDialect};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

/// 捕获 panic 载荷文本（耗尽/毒锁断言的判据面）。
fn panic_message_of(op: impl FnOnce()) -> Option<String> {
    catch_unwind(AssertUnwindSafe(op)).err().map(|payload| {
        payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_string()))
            .unwrap_or_default()
    })
}

/// 形状一：三替身各经 `&dyn` 端口对象调用（对象安全注入形，与三端口 1:1）。
#[test]
fn doubles_inject_through_dyn_port_objects() {
    let mut json = MockJson::new();
    json.push_decode(Ok(Json::Int(7)));
    let dyn_json: &dyn JsonPort<Err = MockParseError> = &json;
    assert_eq!(dyn_json.decode("j").unwrap(), Json::Int(7));
    assert_eq!(json.decoded_inputs(), ["j"]);

    let mut sql = MockSqlDialect::new();
    sql.push_quote_ident(Ok("\"t\"".to_string()));
    let dyn_sql: &dyn SqlDialectPort<Err = MockParseError> = &sql;
    assert_eq!(dyn_sql.quote_ident("t").unwrap(), "\"t\"");
    assert_eq!(sql.quoted_idents(), ["t"]);

    let mut md = MockMarkdown::new();
    md.push_parse(Ok(vec![MdEvent::Text("x".to_string())]));
    let dyn_md: &dyn MarkdownPort<Err = MockParseError> = &md;
    assert_eq!(dyn_md.parse("# x").unwrap().len(), 1);
    assert_eq!(md.sources(), ["# x"]);
}

/// 形状二：泛型采用方注入（doctest 形的专项化）：每个端口一条成功路 + 一条
/// 错误注入路，错误文本经 `Display` 出消费者面。
#[test]
fn doubles_inject_through_generic_consumers() {
    fn read_port<J: JsonPort>(j: &J) -> Result<i64, String>
    where
        J::Err: std::fmt::Display,
    {
        match j.decode("{}") {
            Ok(Json::Int(n)) => Ok(n),
            Ok(_) => Err("非整数".to_string()),
            Err(e) => Err(e.to_string()),
        }
    }

    let mut ok = MockJson::new();
    ok.push_decode(Ok(Json::Int(42)));
    assert_eq!(read_port(&ok).unwrap(), 42);

    let mut boom = MockJson::new();
    boom.push_decode(Err(MockParseError::new("bad json")));
    assert_eq!(read_port(&boom).unwrap_err(), "mock parse error: bad json");

    fn quote<S: SqlDialectPort>(s: &S, id: &str) -> Result<String, String>
    where
        S::Err: std::fmt::Display,
    {
        s.quote_ident(id).map_err(|e| e.to_string())
    }
    let mut sql = MockSqlDialect::new();
    sql.push_quote_ident(Ok("[i]".to_string()));
    assert_eq!(quote(&sql, "i").unwrap(), "[i]");

    fn parse<M: MarkdownPort>(m: &M, src: &str) -> Result<usize, String>
    where
        M::Err: std::fmt::Display,
    {
        m.parse(src).map(|ev| ev.len()).map_err(|e| e.to_string())
    }
    let mut md = MockMarkdown::new();
    md.push_parse(Ok(vec![
        MdEvent::Enter(MdTag::Paragraph),
        MdEvent::Text("t".to_string()),
        MdEvent::Exit(MdTag::Paragraph),
    ]));
    assert_eq!(parse(&md, "# t").unwrap(), 3);
}

/// 跨线程共享：4 线程并发 `decode`，每步恰耗一个脚本步（4 脚本 4 消费，值
/// 互不重复）、记录面四条输入全量留痕（Mutex 串行化，无丢步无重放）。
#[test]
fn mock_shared_across_threads_consumes_exactly_one_step_per_call() {
    let mut script = MockJson::new();
    for v in 0..4u64 {
        script.push_decode(Ok(Json::Int(v as i64)));
    }
    let mock = Arc::new(script);

    let handles: Vec<_> = (0..4)
        .map(|t| {
            let m = Arc::clone(&mock);
            std::thread::spawn(move || m.decode(&format!("t{t}")).unwrap())
        })
        .collect();
    let mut got: Vec<i64> = handles
        .into_iter()
        .map(
            |h| match h.join().expect("线程不得 panic（4 脚本对 4 调用）") {
                Json::Int(v) => v,
                other => panic!("脚本外值 {other:?}"),
            },
        )
        .collect();
    got.sort_unstable();
    assert_eq!(got, [0, 1, 2, 3], "每步恰耗一个脚本步，值互不重复");

    let mut inputs = mock.decoded_inputs();
    inputs.sort();
    assert_eq!(inputs, ["t0", "t1", "t2", "t3"], "记录面全量留痕");
}

/// 毒锁 fail-fast：脚本耗尽 panic 发生在持锁临界区内 ⇒ 实例整体报废；即使
/// 事后补 push 新脚本，后续调用也必须按 `runtime::lock` 纪律 panic（毒锁
/// 传播），不得静默回退到「新脚本照常出队」。
#[test]
fn in_call_panic_poisons_instance_fail_fast() {
    let mut mock = MockJson::new();

    let first = panic_message_of(|| {
        let _ = mock.decode("x");
    });
    assert!(
        first
            .as_deref()
            .unwrap_or_default()
            .contains("脚本队列已耗尽"),
        "首 panic=耗尽 fail-fast，得 {first:?}"
    );

    // 补 push 新脚本再调用：push（取锁写入面）本身就已按毒锁纪律 panic——
    // 状态不可信的实例连脚本队列都拒绝写入，不存在「重置后假装健康」路径。
    let second = panic_message_of(|| {
        mock.push_decode(Ok(Json::Int(9)));
        let _ = mock.decode("y");
    });
    assert!(
        second.as_deref().unwrap_or_default().contains("poisoned"),
        "实例报废后必须毒锁 fail-fast，得 {second:?}"
    );
}

/// 耗尽 panic 消息全表：三替身全部端口方法各自点名自己的脚本队列（fail-fast
/// 信号可定位到是哪条队列被误用）。每探针一枚新替身——首次耗尽 panic 已令
/// 实例报废（毒锁，见上一测），旧实例探不了第二条队列。
/// 每探针=新替身空脚本上触发一次调用，返回捕获的 panic 文本。
type ExhaustionProbe = fn() -> Option<String>;

#[test]
fn exhaustion_panic_names_the_script_queue_for_every_method() {
    let probes: [(&str, ExhaustionProbe); 5] = [
        ("decode", || {
            panic_message_of(|| {
                let _ = MockJson::new().decode("a");
            })
        }),
        ("encode", || {
            panic_message_of(|| {
                let _ = MockJson::new().encode(&Json::Null);
            })
        }),
        ("quote_ident", || {
            panic_message_of(|| {
                let _ = MockSqlDialect::new().quote_ident("a");
            })
        }),
        ("placeholder", || {
            panic_message_of(|| {
                let _ = MockSqlDialect::new().placeholder(1);
            })
        }),
        ("parse", || {
            panic_message_of(|| {
                let _ = MockMarkdown::new().parse("a");
            })
        }),
    ];
    for (what, probe) in probes {
        let msg = probe();
        assert!(
            msg.as_deref().unwrap_or_default().contains(what),
            "耗尽消息须点名 {what}，得 {msg:?}"
        );
        assert!(
            msg.as_deref()
                .unwrap_or_default()
                .contains("脚本队列已耗尽"),
            "{what}: {msg:?}"
        );
    }
}

/// 记录面契约：拥有快照（后继调用不改先前快照）+ decode/encode 双队列互不
/// 串线（encode 调用不进 decoded_inputs，反之亦然）。
#[test]
fn record_face_is_owning_snapshot_and_queues_stay_independent() {
    let mut mock = MockJson::new();
    mock.push_decode(Ok(Json::Null));
    mock.decode("first").unwrap();

    let snapshot = mock.decoded_inputs();
    assert_eq!(snapshot, ["first"]);

    mock.push_encode(Ok("e".to_string()));
    mock.encode(&Json::Int(1)).unwrap();
    mock.push_decode(Ok(Json::Null));
    mock.decode("second").unwrap();

    assert_eq!(snapshot, ["first"], "先前快照不受后继调用影响");
    assert_eq!(mock.decoded_inputs(), ["first", "second"]);
    assert_eq!(
        mock.encoded_values(),
        [Json::Int(1)],
        "encode 记录面只收 encode 输入"
    );
}
