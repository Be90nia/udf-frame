#![cfg(feature = "json")]
//! G25-D1/D3 三入口限额/错误优先序：已知长度入口 size-limit > UTF-8 > JSON
//! syntax；Reader 只读 MAX+1（受限读取窗口内首个失败），不无限读、不 drain
//! 余量。`decode_slice` 超限先于 UTF-8 扫描（G25-D1：MAX+1 且首字节非法
//! UTF-8 必须立即 OverLimit，错误信息不含 UTF-8 文案）。

mod priority {
    use std::io::{Cursor, Read};

    use std_ext::json::{JsonMode, MAX_INPUT_BYTES, decode, decode_slice, decode_str};

    /// 记录底层实际读出字节数的 reader（钉死「Reader 不 drain 超限余量」）。
    struct Counting {
        inner: Cursor<Vec<u8>>,
        served: usize,
    }

    impl Counting {
        fn new(data: Vec<u8>) -> Self {
            Self {
                inner: Cursor::new(data),
                served: 0,
            }
        }
    }

    impl Read for Counting {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.inner.read(buf)?;
            self.served += n;
            Ok(n)
        }
    }

    fn oversize_valid() -> Vec<u8> {
        let mut v = b"{\"a\":1}".to_vec();
        v.resize(MAX_INPUT_BYTES + 1, b' ');
        v
    }

    fn oversize_invalid_utf8() -> Vec<u8> {
        let mut v = vec![0xFF]; // 首字节即非法 UTF-8
        v.resize(MAX_INPUT_BYTES + 1, b'a');
        v
    }

    #[test]
    fn slice_size_limit_precedes_utf8_scan() {
        // G25-D1：MAX+1 且首字节非法 UTF-8 ⇒ OverLimit（不扫描全输入、不产 UTF-8 错误）
        let err = decode_slice(&oversize_invalid_utf8(), JsonMode::Tolerant).unwrap_err();
        assert!(err.message.contains("exceeds"), "got: {}", err.message);
        assert!(
            !err.message.contains("UTF-8"),
            "超限错误不得携带 UTF-8 文案: {}",
            err.message
        );
        assert_eq!((err.line, err.column), (0, 0));
    }

    #[test]
    fn slice_oversized_valid_utf8_also_overlimit() {
        let err = decode_slice(&oversize_valid(), JsonMode::Strict).unwrap_err();
        assert!(err.message.contains("exceeds"), "got: {}", err.message);
    }

    #[test]
    fn str_oversized_reports_overlimit() {
        let s = String::from_utf8(oversize_valid()).unwrap();
        let err = decode_str(&s, JsonMode::Strict).unwrap_err();
        assert!(err.message.contains("exceeds"), "got: {}", err.message);
    }

    #[test]
    fn reader_window_invalid_utf8_reports_read_error() {
        // G25-D3：窗口内 UTF-8 非法 ⇒ read/UTF-8 首败（不继续读 EOF 确认总长；
        // 该输入同时超限，但窗口内 UTF-8 先败——入口差异被钉死）
        let mut v = vec![0xFF; 64];
        v.resize(MAX_INPUT_BYTES + 1, b'a');
        let err = decode(Cursor::new(v), JsonMode::Tolerant).unwrap_err();
        assert!(err.message.contains("read"), "got: {}", err.message);
        assert_eq!((err.line, err.column), (0, 0));
    }

    #[test]
    fn reader_oversized_valid_stops_at_max_plus_one() {
        // G25-D3/mutation 面：take(MAX+1) 生效——恰读 MAX+1 即停，不 drain 余量
        let mut data = oversize_valid();
        data.push(b' '); // MAX+2
        let mut r = Counting::new(data);
        let err = decode(&mut r, JsonMode::Strict).unwrap_err();
        assert!(err.message.contains("exceeds"), "got: {}", err.message);
        assert_eq!(
            r.served,
            MAX_INPUT_BYTES + 1,
            "Reader 恰好读 MAX+1 即停（读到 MAX+2 = 限读失效）"
        );
    }

    #[test]
    fn invalid_utf8_within_limit_slice_vs_reader() {
        // 同一非法字节内容：slice 判 UTF-8 错误、Reader 判 read 错误——
        // 入口差异（已知长度入口 vs 窗口首败）显式钉死
        let v = vec![0xFF; 64];
        let err = decode(Cursor::new(v.clone()), JsonMode::Strict).unwrap_err();
        assert!(err.message.contains("read"), "got: {}", err.message);
        let err = decode_slice(&v, JsonMode::Strict).unwrap_err();
        assert!(err.message.contains("UTF-8"), "got: {}", err.message);
    }
}
