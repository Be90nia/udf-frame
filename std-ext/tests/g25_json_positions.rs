#![cfg(feature = "json")]
//! G25-D5/D6 位置与行终止语义。
//!
//! 列单位=**字节列**（行内字节偏移+1）：serde_json 侧以多字节前缀向量本机
//! 实测钉死（2026-12-17 Windows/rustc 1.96.0，日文/emoji 前缀的列差=字节数
//! 而非字符数）；未闭合块注释列同单位统一。行注释终止=`\n` 或 `\r`（CRLF
//! 两字节整体保留，CR-only 不再吞后续文本，G25-D6；与提炼来源 Go
//! json_reader 常规行终止符语义一致）；本域自算位置把 `\r`/`\r\n` 各记一次
//! 换行，serde 自己的行号只认 `\n`（host 语义，坐标源差异显式声明）。

mod positions {
    use std_ext::json::{JsonMode, decode_str};

    // ---- G25-D5：serde 列单位=byte column（本机实测锚定）----

    #[test]
    fn serde_column_is_byte_based_after_multibyte_prefix() {
        // `"日本語"` 止于 byte 11，junk 'j' 在 byte 12 → 列 13（字符列会是 6）
        let err = decode_str("\"日本語\" junk", JsonMode::Strict).unwrap_err();
        assert_eq!((err.line, err.column), (1, 13), "got: {err:?}");
        // 'x' 在 byte 11 → 列 12（字符列会是 5）
        let err = decode_str("{\"日本\": x}", JsonMode::Strict).unwrap_err();
        assert_eq!((err.line, err.column), (1, 12), "got: {err:?}");
        // emoji（4 字节）：junk 在 byte 11 → 列 12（字符列会是 6）
        let err = decode_str("\"😀😀\" junk", JsonMode::Strict).unwrap_err();
        assert_eq!((err.line, err.column), (1, 12), "got: {err:?}");
    }

    #[test]
    fn serde_column_on_second_line_is_line_relative_bytes() {
        // 尾随内容从 line2 首字符起算（byte 4，行首 byte 4）→ 列 1
        let err = decode_str("\"x\"\n\"日本\" junk", JsonMode::Strict).unwrap_err();
        assert_eq!((err.line, err.column), (2, 1), "got: {err:?}");
    }

    // ---- 未闭合块注释：列单位统一为字节 ----

    #[test]
    fn unterminated_comment_column_is_byte_based() {
        // `"日本" ` 占 9 字节（日/本各 3 字节），开注 `/` 在 byte 9 → 列 10
        //（字符列会是 6——字节列与字符列在此向量上判别）
        let err = decode_str("\"日本\" /* open", JsonMode::Tolerant).unwrap_err();
        assert_eq!((err.line, err.column), (1, 10), "got: {err:?}");
    }

    // ---- G25-D6：行注释终止 = `\n` 或 `\r`；CRLF 整体保留 ----

    #[test]
    fn line_comment_terminates_at_lf() {
        let v = decode_str("{\"a\": 1, // c\n\"b\": 2}", JsonMode::Tolerant).unwrap();
        assert_eq!(v["b"], 2);
    }

    #[test]
    fn line_comment_terminates_at_crlf() {
        let v = decode_str("{\"a\": 1, // c\r\n\"b\": 2}", JsonMode::Tolerant).unwrap();
        assert_eq!(v["b"], 2);
    }

    #[test]
    fn line_comment_terminates_at_cr_only() {
        // CR-only 行尾：注释在 `\r` 终止，后续成员不被吞（G25-D6 修复面）
        let v = decode_str("{\"a\": 1, // c\r\"b\": 2}", JsonMode::Tolerant).unwrap();
        assert_eq!(v["b"], 2);
    }

    #[test]
    fn cr_only_lines_count_in_raw_positions() {
        // 本域自算位置（未闭合注释）把孤立 `\r` 记一次换行：开注在第 2 行
        let err = decode_str("1,\r/* open", JsonMode::Tolerant).unwrap_err();
        assert_eq!((err.line, err.column), (2, 1), "got: {err:?}");
        // CRLF 只记一次换行
        let err = decode_str("1,\r\n/* open", JsonMode::Tolerant).unwrap_err();
        assert_eq!((err.line, err.column), (2, 1), "got: {err:?}");
    }
}
