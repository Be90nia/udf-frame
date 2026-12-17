//! G09（#285）整改钉子：非 Unicode 错误值 Debug/Display/source 全面脱敏 + 逐键读取一致性契约。
//!
//! 票面验收（冻结）：`EnvError::NotUnicode` 与 `ConfigError::NotUnicode` 构造含可识别
//! 秘密标记的 OsString，断言 `format!("{err:?}")`、Display 与 source 链均不含标记；
//! 变体名称/字段类型不变，显式模式匹配仍可无损取回原始值；Unix 非 UTF-8 字节与
//! Windows 未配对 UTF-16 代理各按平台覆盖（不可构造项按平台 N/A，不伪造）。

use skeleton::config::{ConfigError, ConfigPort, EnvError, EnvSource};
use std::ffi::OsString;

/// 唯一可识别标记：若任何打印面泄露原始值，断言文本会直接暴露泄露点。
const SECRET: &str = "SECRET-MARKER-9Q7X";

/// 含秘密标记 + 平台特有非法标量的 OsString。
///
/// Windows：WTF-16 编码 + 未配对代理项 `0xD800`（非 Unicode 标量值）；
/// Unix：非 UTF-8 字节 `0xFF`。两平台各自构造，不伪造对方平台形态。
fn non_unicode_secret() -> OsString {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        let mut wide: Vec<u16> = SECRET.encode_utf16().collect();
        wide.push(0xD800); // 未配对代理项：非 Unicode 标量值
        OsString::from_wide(&wide)
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        let mut bytes = SECRET.as_bytes().to_vec();
        bytes.push(0xFF); // 非 UTF-8 字节
        OsString::from_vec(bytes)
    }
}

/// 票面 G09-D1：`EnvError::NotUnicode` 的 Debug/Display/source 默认面不得输出原始值。
#[test]
fn env_error_not_unicode_never_prints_raw_value() {
    let err = EnvError::NotUnicode(non_unicode_secret());

    let debug = format!("{err:?}");
    assert!(!debug.contains(SECRET), "Debug 泄露原始值: {debug}");
    assert!(debug.contains("NotUnicode"), "错误类别可辨: {debug}");

    let display = err.to_string();
    assert!(!display.contains(SECRET), "Display 泄露原始值: {display}");
    assert!(
        std::error::Error::source(&err).is_none(),
        "source 链无原始值可泄"
    );

    // 保真 ≠ 默认可打印：显式模式匹配仍可无损取回原始 OsString（变体形状不变）
    match err {
        EnvError::NotUnicode(value) => assert_eq!(value, non_unicode_secret()),
        other => panic!("变体形状不得改变: {other:?}"),
    }
}

/// 票面 G09-D1：`ConfigError::NotUnicode` 同口径（键名可辨、值脱敏）。
#[test]
fn config_error_not_unicode_never_prints_raw_value() {
    let err = ConfigError::NotUnicode {
        key: "APP_TOKEN".to_string(),
        value: non_unicode_secret(),
    };

    let debug = format!("{err:?}");
    assert!(!debug.contains(SECRET), "Debug 泄露原始值: {debug}");
    assert!(debug.contains("APP_TOKEN"), "键名可辨: {debug}");

    let display = err.to_string();
    assert!(!display.contains(SECRET), "Display 泄露原始值: {display}");
    assert!(
        std::error::Error::source(&err).is_none(),
        "source 链无原始值可泄"
    );

    match err {
        ConfigError::NotUnicode { key, value } => {
            assert_eq!(key, "APP_TOKEN");
            assert_eq!(value, non_unicode_secret());
        }
        other => panic!("变体形状不得改变: {other:?}"),
    }
}

/// 逐键读取一致性（G09-D2）：`EnvSource::get` 是逐键读取，一次 `load` 的多次 get
/// **没有**跨键快照承诺。实现可在两次 get 之间切换 generation，`ConfigPort` 如实
/// 装配出「旧值 + 新值」组合——这是逐键契约的合法行为，不是 framework bug；
/// 需要一致快照的宿主应在调用前冻结环境或注入不可变快照实现（[`MockEnv`] 形）。
struct GenerationEnv {
    reads: std::sync::atomic::AtomicU32,
}

impl EnvSource for GenerationEnv {
    fn get(&self, _key: &str) -> Result<String, EnvError> {
        let n = self
            .reads
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(format!("gen{}", n + 1))
    }
}

#[derive(Debug, PartialEq)]
struct TwoKeys {
    first: String,
    second: String,
}

struct TwoKeyLoader;

impl ConfigPort for TwoKeyLoader {
    type Config = TwoKeys;

    fn load(&self, env: &dyn EnvSource) -> Result<TwoKeys, ConfigError> {
        let read = |key: &str| -> Result<String, ConfigError> {
            env.get(key).map_err(|e| match e {
                EnvError::Missing => ConfigError::Missing {
                    key: key.to_string(),
                },
                EnvError::NotUnicode(value) => ConfigError::NotUnicode {
                    key: key.to_string(),
                    value,
                },
            })
        };
        Ok(TwoKeys {
            first: read("K1")?,
            second: read("K2")?,
        })
    }
}

#[test]
fn config_port_load_is_per_key_reads_without_snapshot_guarantee() {
    let env = GenerationEnv {
        reads: std::sync::atomic::AtomicU32::new(0),
    };
    let cfg = TwoKeyLoader.load(&env).expect("两次 get 均成功");
    assert_eq!(
        cfg,
        TwoKeys {
            first: "gen1".to_string(),
            second: "gen2".to_string(),
        },
        "逐键语义：同一 load 内两次 get 可观察到环境变化；契约不提供跨键快照"
    );
}
