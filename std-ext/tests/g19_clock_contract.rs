//! G19 #295 整改增量契约测试（public API 面；inline R1-R20/S1-S5 之外）：
//!
//! - 平台表示域交集（Windows FILETIME 1601 下界 vs RFC era 0000–9999）；
//! - `-00:00` unknown-offset 信息损失钉死；
//! - >9 位小数**向过去截断**方向（`.9999999999` 不进位）与 frac 后错误位；
//! - 错误优先序链（结构→数字→值域 hour→minute→闰秒→月→日）；
//! - 400 年 Gregorian 闰年周期 + 每月天数边界；
//! - 偏移 ±23:59 边界与 UTC 跨日/跨 era 成因对照；
//! - 负 epoch 亚秒借位 roundtrip 与秒定宽形向过去截断方向。

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use std_ext::clock::rfc3339::{
    TimeParseError, format_rfc3339, format_rfc3339_seconds, parse_rfc3339, parse_rfc3339_weak,
};

/// (unix 秒, 纳秒) → SystemTime（负秒规范借位构造：-(|s|−nanos)）。
fn st(secs: i64, nanos: u32) -> SystemTime {
    if secs >= 0 {
        UNIX_EPOCH + Duration::new(secs as u64, nanos)
    } else {
        UNIX_EPOCH - Duration::new((-secs) as u64 - 1, 1_000_000_000 - nanos)
    }
}

fn err(s: &str) -> TimeParseError {
    parse_rfc3339(s).unwrap_err()
}

// —— G19-D2：表示域交集（RFC era ∩ 平台 SystemTime 可表示范围）——

#[test]
fn platform_era_intersection_boundary_is_platform_dependent() {
    // 1600-06-15T12:00:00Z：RFC 合法 + era（0000–9999）合法；
    // Windows FILETIME 表示域自 1601-01-01 起算 → 平台不可表示。
    let s = "1600-06-15T12:00:00Z";
    #[cfg(target_os = "windows")]
    {
        // std 版本行为面不钉死（1.87 可 Ok / 1.96 起 OutOfRange），只钉两个
        // 诚实出口：Ok 时值自洽 roundtrip，Err 时必须 OutOfRange{at:19}。
        match parse_rfc3339(s) {
            Ok(v) => assert_eq!(format_rfc3339(v), s),
            Err(TimeParseError::OutOfRange { at: 19 }) => {} // 偏移段起点
            other => panic!("平台边界只允许 Ok(自洽) 或 OutOfRange{{at:19}}，实得 {other:?}"),
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let v = parse_rfc3339(s).expect("非 Windows 全 era 可表示");
        assert_eq!(format_rfc3339(v), s);
    }
    // era 成因对照（R13 已钉 at:19 精确值，此处只作成因文档对照不改口径）：
    // parse_rfc3339("0000-01-01T00:00:00+01:00") 全平台恒 OutOfRange{at:19}。
}

// —— G19-D3：-00:00 unknown local offset 信息损失 ——

#[test]
fn minus_zero_unknown_offset_metadata_loss_is_pinned() {
    // -00:00（§4.3 unknown local offset）值面 == Z == +00:00（strict）==
    // 缺偏移（weak）——三者同值正是文档声明的信息损失面：unknown 标记
    // 不可从 SystemTime 恢复。
    let epoch = SystemTime::UNIX_EPOCH;
    assert_eq!(parse_rfc3339("1970-01-01T00:00:00-00:00"), Ok(epoch));
    assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Ok(epoch));
    assert_eq!(parse_rfc3339("1970-01-01T00:00:00+00:00"), Ok(epoch));
    assert_eq!(parse_rfc3339_weak("1970-01-01T00:00:00-00:00"), Ok(epoch));
    assert_eq!(parse_rfc3339_weak("1970-01-01T00:00:00"), Ok(epoch));
    // 对照：-00:01 是真实负偏移（非 unknown 惯例），UTC = local − (−60s) = +60s。
    assert_eq!(
        parse_rfc3339("1970-01-01T00:00:00-00:01"),
        Ok(epoch + Duration::from_secs(60))
    );
}

// —— G19-D4：>9 位小数截断方向 + frac 错误位 ——

#[test]
fn fraction_truncation_direction_pins_no_rounding() {
    // .9999999999 → .999999999（向过去截断；若误四舍五入会进位到下一整秒）。
    // Windows 100ns 粒度：parse 构造侧与 st() 构造侧同量化（R7 同款 armor）。
    let parsed = parse_rfc3339("1970-01-01T00:00:00.9999999999Z");
    assert_eq!(parsed, Ok(st(0, 999_999_999)));
    let formatted = format_rfc3339(parsed.unwrap());
    #[cfg(target_os = "windows")]
    assert_eq!(formatted, "1970-01-01T00:00:00.9999999Z");
    #[cfg(not(target_os = "windows"))]
    assert_eq!(formatted, "1970-01-01T00:00:00.999999999Z");
    // frac 数字后的非法字符：frac 先行验证，错误落非法字符字节位（at=23）。
    assert!(matches!(
        err("1970-01-01T00:00:00.123xZ"),
        TimeParseError::InvalidDigit { at: 23, byte: b'x' }
    ));
    // 错误 `at` 是 UTF-8 字节偏移：多字节字符按首字节计位（'ü' 起于字节 19）。
    assert!(matches!(
        err("1970-01-01T00:00:00üZ"),
        TimeParseError::InvalidDigit { at: 19, byte: 0xC3 }
    ));
}

// —— G19-D6：错误优先序链 ——

#[test]
fn error_precedence_chain_is_pinned() {
    // 文档序：结构 → 数字 → 值域（hour→minute→second）→ 闰秒 → 月 → 日 → 偏移。
    // 多字段同时越界时先到先报（左字段优先）。
    assert_eq!(
        err("2024-13-45T99:99:60Z"),
        TimeParseError::OutOfRange { at: 11 },
        "hour 先于 minute/闰秒/月/日"
    );
    assert_eq!(
        err("2024-01-01T00:99:60Z"),
        TimeParseError::OutOfRange { at: 14 },
        "minute 先于闰秒"
    );
    assert_eq!(
        err("2024-13-45T00:00:60Z"),
        TimeParseError::LeapSecond { at: 17 },
        "闰秒先于月/日"
    );
    assert_eq!(
        err("2024-13-45T00:00:00Z"),
        TimeParseError::OutOfRange { at: 5 },
        "月先于日"
    );
    assert_eq!(
        err("2024-01-45T00:00:00Z"),
        TimeParseError::OutOfRange { at: 8 }
    );
}

// —— G19-D6：400 年 Gregorian 闰年周期 + 每月天数 ——

#[test]
fn gregorian_400y_leap_cycle_and_month_lengths_property() {
    // 02-29 可解析 ⇔ 闰年规则 (y%4==0 && (y%100!=0 || y%400==0))；
    // 覆盖 1900/2100/2200/2300 世纪非闰与 2000/2400 四百年闰。
    for y in 1899u32..=2301 {
        let s = format!("{y:04}-02-29T00:00:00Z");
        let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
        assert_eq!(parse_rfc3339(&s).is_ok(), leap, "{y} 闰年规则");
    }
    // 每月天数边界：当月最大日可解析、+1 拒（OutOfRange{at:8}）。
    let samples = [
        (2024u32, 1u32, 31u32),
        (2024, 2, 29),
        (2023, 2, 28),
        (2024, 4, 30),
        (2024, 12, 31),
        (2000, 2, 29),
        (1900, 2, 28),
    ];
    for (y, m, last) in samples {
        let ok = format!("{y:04}-{m:02}-{last:02}T00:00:00Z");
        assert!(parse_rfc3339(&ok).is_ok(), "{ok}");
        let bad = format!("{y:04}-{m:02}-{:02}T00:00:00Z", last + 1);
        assert_eq!(
            parse_rfc3339(&bad),
            Err(TimeParseError::OutOfRange { at: 8 }),
            "{bad}"
        );
    }
}

// —— G19-D6：偏移 ±23:59 边界与 UTC 跨日 ——

#[test]
fn offset_pm2359_edge_and_utc_day_crossing() {
    let epoch = SystemTime::UNIX_EPOCH;
    // +23:59：UTC = local − 23:59h → 跨 UTC 日回 1969-12-31T00:01:00Z（负秒，era 内）。
    assert_eq!(
        parse_rfc3339("1970-01-01T00:00:00+23:59"),
        Ok(st(-86_340, 0))
    );
    assert_eq!(format_rfc3339(st(-86_340, 0)), "1969-12-31T00:01:00Z");
    // -23:59：UTC = local + 23:59h → 同日 23:59:00Z（跨 UTC 日向未来，era 内）。
    assert_eq!(
        parse_rfc3339("1970-01-01T00:00:00-23:59"),
        Ok(epoch + Duration::from_secs(86_340))
    );
    // weak ±HHMM 无冒号：形态放宽不改变值语义。
    assert_eq!(
        parse_rfc3339_weak("1970-01-01T00:00:00+2359"),
        parse_rfc3339("1970-01-01T00:00:00+23:59")
    );
    // 偏移字段值域精确位：hour 24 → at:20（字段起始）、minute 60 → at:23。
    assert_eq!(
        parse_rfc3339("1970-01-01T00:00:00+24:00"),
        Err(TimeParseError::OutOfRange { at: 20 })
    );
    assert_eq!(
        parse_rfc3339("1970-01-01T00:00:00+23:60"),
        Err(TimeParseError::OutOfRange { at: 23 })
    );
}

// —— G19-D6：负 epoch 亚秒借位 roundtrip ——

#[test]
fn negative_epoch_subsecond_borrow_roundtrip() {
    // 借位方向显式钉：-0.5s → 1969-12-31T23:59:59.5Z（不跨入 1970）；
    // 秒定宽形向过去截断到整秒（同 S2 方向，负借位样本补全精度 roundtrip）。
    assert_eq!(
        format_rfc3339(st(-1, 500_000_000)),
        "1969-12-31T23:59:59.5Z"
    );
    assert_eq!(
        format_rfc3339_seconds(st(-1, 500_000_000)),
        "1969-12-31T23:59:59Z"
    );
    // Windows 100ns 粒度 armor：亚秒样本取 100ns 整倍数（r7 同款）。
    let samples = [
        (-1i64, 999_999_900u32),
        (-2, 100_000_000),
        (-86_400, 999_999_900),
    ];
    for (secs, nanos) in samples {
        let time = st(secs, nanos);
        let s = format_rfc3339(time);
        assert_eq!(parse_rfc3339(&s), Ok(time), "{s}");
        assert_eq!(
            parse_rfc3339(&format_rfc3339_seconds(time)),
            Ok(st(secs, 0)),
            "{s} 秒定宽形 roundtrip 到 floor-second"
        );
    }
}
