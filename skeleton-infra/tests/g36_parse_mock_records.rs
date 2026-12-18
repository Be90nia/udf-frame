#![cfg(feature = "testing")]
//! G36 整改证据（issue#312）：调用记录资源治理（有界/丢弃计数/clear/take）、
//! 并发 FIFO = 锁内线性化（channel 显式串行化，不依赖线程 spawn 序）。
//!
//! 并发等待纪律（wave2b 教训）：全部等待用 `recv_timeout` 给足余量（10s/步
//! ——轮询窗短、停滞界宽、循环上限松），停滞即 panic 红，禁无限等。

use skeleton::parse::{Json, JsonPort, MarkdownPort, MdEvent, SqlDialectPort};
use skeleton_infra::parse_mock::{MockJson, MockMarkdown, MockParseError, MockSqlDialect};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

/// 带停滞界的接收（超时即红，禁无限等）。
fn expect_recv<T>(rx: &mpsc::Receiver<T>, what: &str) -> T {
    rx.recv_timeout(Duration::from_secs(10))
        .unwrap_or_else(|_| panic!("{what}: 10s 内未收到信号（并发停滞）"))
}

/// 有界记录（G36-D1）：配额满丢弃**新**条目并显式计数，禁静默截断；
/// 各记录面独立配额；默认无界（不设限零丢弃）。
#[test]
fn record_limit_drops_overflow_with_explicit_count() {
    let mut mock = MockJson::new();
    mock.set_record_limit(Some(1));
    mock.push_decode(Ok(Json::Null));
    mock.push_decode(Ok(Json::Null));
    mock.push_encode(Ok("e".to_owned()));
    mock.push_encode(Ok("e".to_owned()));
    mock.decode("kept").unwrap();
    mock.decode("dropped").unwrap();
    mock.encode(&Json::Int(1)).unwrap();
    mock.encode(&Json::Int(2)).unwrap();
    assert_eq!(mock.decoded_inputs(), ["kept"], "配额内保留");
    assert_eq!(mock.encoded_values(), [Json::Int(1)], "encode 面独立配额");
    assert_eq!(mock.dropped_records(), 2, "丢弃必计数（每条记录面各丢 1）");

    // Markdown 单记录面同契约
    let mut md = MockMarkdown::new();
    md.set_record_limit(Some(1));
    md.push_parse(Ok(vec![MdEvent::Text("x".to_owned())]));
    md.push_parse(Err(MockParseError::new("skip")));
    md.parse("kept").unwrap();
    assert!(md.parse("dropped").is_err());
    assert_eq!(md.sources(), ["kept"]);
    assert_eq!(md.dropped_records(), 1);

    // 默认无界：不设限不丢（既有断言路径不受影响）
    let mut unbounded = MockJson::new();
    unbounded.push_decode(Ok(Json::Null));
    unbounded.push_decode(Ok(Json::Null));
    unbounded.decode("a").unwrap();
    unbounded.decode("b").unwrap();
    assert_eq!(unbounded.dropped_records(), 0);
    assert_eq!(unbounded.decoded_inputs(), ["a", "b"]);
}

/// clear/take_records（G36-D1）：取走即清空并归零丢弃计数（新统计窗）；
/// 只动记录面不动脚本队列（clear 后脚本照常消费）。
#[test]
fn take_and_clear_records_recycle_and_reset_window() {
    let mut mock = MockSqlDialect::new();
    mock.push_quote_ident(Ok("q".to_owned()));
    mock.push_placeholder(Ok("$1".to_owned()));
    mock.quote_ident("t").unwrap();
    mock.placeholder(1).unwrap();

    let (idents, nths) = mock.take_records();
    assert_eq!(idents, ["t"]);
    assert_eq!(nths, [1]);
    assert!(mock.quoted_idents().is_empty(), "取走即清空");
    assert!(mock.placeholder_nths().is_empty());

    // take 归零丢弃计数：新窗从 0 起算
    mock.set_record_limit(Some(1));
    mock.push_quote_ident(Ok("q".to_owned()));
    mock.push_quote_ident(Ok("q".to_owned()));
    mock.quote_ident("a").unwrap();
    mock.quote_ident("b").unwrap();
    assert_eq!(mock.dropped_records(), 1);
    mock.clear_records();
    assert_eq!(mock.dropped_records(), 0, "clear 归零开启新统计窗");
    assert!(mock.quoted_idents().is_empty());

    // clear 只动记录面：脚本队列不受影响（队列与记录面分离）
    mock.push_quote_ident(Ok("q".to_owned()));
    assert_eq!(mock.quote_ident("after-clear").unwrap(), "q");
    assert_eq!(mock.quoted_idents(), ["after-clear"]);
}

/// 并发 FIFO = 锁内线性化（G36-D2）：消费序由**显式 channel 串行化**钉死，
/// 与线程 spawn 顺序无关（逆序 spawn、正序放行）；放行序决定获锁序与脚本
/// 分配序（t0→脚本[0]、t1→脚本[1]、t2→脚本[2]）。
#[test]
fn consumption_order_follows_explicit_serialization_not_spawn_order() {
    let mut script = MockJson::new();
    for v in 0..3u64 {
        script.push_decode(Ok(Json::Int(v as i64)));
    }
    let mock = Arc::new(script);
    let (ack_tx, ack_rx) = mpsc::channel::<(String, i64)>();

    // 逆序 spawn（t2 先起）：若消费序依赖 spawn 序则本测必红。
    // 每线程独立 permit 通道（Receiver 非 Sync 不可共享；独立通道也杜绝
    // 「错拿他人 permit」）——主线程按放行序逐个发牌。
    let names = ["t2", "t1", "t0"];
    // 发牌表带名字：spawn 逆序 ⇒ Vec 下标与放行序不同，按下标发牌会错发
    let mut permit_txs: Vec<(&str, mpsc::Sender<()>)> = Vec::new();
    let handles: Vec<_> = names
        .iter()
        .map(|name| {
            let m = Arc::clone(&mock);
            let ack = ack_tx.clone();
            let thread_name = (*name).to_owned();
            let (permit_tx, permit_rx) = mpsc::channel::<()>();
            permit_txs.push((*name, permit_tx));
            std::thread::spawn(move || {
                expect_recv(&permit_rx, &format!("{thread_name} 等 permit"));
                let v = m.decode(&thread_name).expect("脚本充足");
                ack.send((
                    thread_name,
                    match v {
                        Json::Int(n) => n,
                        other => panic!("脚本外值 {other:?}"),
                    },
                ))
                .expect("ack 通道存活");
            })
        })
        .collect();
    drop(ack_tx);

    // 正序放行：每放行一个等其 ack 再放下一个 ⇒ 获锁序=放行序（串行化钉死）
    for (idx, name) in ["t0", "t1", "t2"].iter().enumerate() {
        permit_txs
            .iter()
            .find(|(n, _)| n == name)
            .expect("worker 通道在册")
            .1
            .send(())
            .expect("worker 存活");
        let (acked, v) = expect_recv(&ack_rx, &format!("等 {name} 完成"));
        assert_eq!(acked, *name, "ack 顺序=放行顺序");
        assert_eq!(
            v, idx as i64,
            "脚本按获锁序分配：{name} 必须拿到脚本[{idx}]"
        );
    }
    drop(permit_txs);
    for h in handles {
        h.join().expect("线程不 panic");
    }
    assert_eq!(
        mock.decoded_inputs(),
        ["t0", "t1", "t2"],
        "消费序=显式串行化序（获锁序），与 spawn 逆序无关"
    );
}
