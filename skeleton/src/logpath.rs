//! 日志根目录解析契约：文件日志落点的可替换端口。
//!
//! 自 `skeleton-infra::logx` 下沉（批 1 契约真下沉，2026-10-18；ADR 0001）：宿主对默认落点不满（如开发态想锚定
//! 采方自己工程根）时实现本 trait 注入 `skeleton_infra::logx::init_with_file`。
//! 默认实现 `DefaultPathResolver`（debug=编译期锚 / release=`.<project>/log`）
//! 是行为件，留在 `skeleton_infra::logx`（`log-fs` feature）。

/// 日志根目录解析契约（`skeleton::clock::Clock` / `skeleton::config::ConfigPort`
/// 同构：契约住契约层，实现件可替换）。宿主对默认落点不满时，实现本 trait
/// 注入 `skeleton_infra::logx::init_with_file`：
///
/// ```no_run
/// struct AppRoot;
///
/// impl skeleton::logpath::LogPathResolver for AppRoot {
///     fn log_root(&self) -> std::path::PathBuf {
///         // env! 在采方 crate 内展开 → 编译期锚=采方工程根
///         std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("log")
///     }
/// }
/// ```
///
/// # 行为契约（G12-D1）
///
/// - **快速、无副作用**：`log_root` 是解析方法——实现方不得在方法内创建目录/文件、
///   写日志或修改全局状态；env/home/配置解析应在**构造期**完成（解析不出合法根 →
///   构造期 typed Err，或由宿主的可失败工厂完成解析），失败语义不进本端口。
/// - **实例内稳定**：同一实例配置不变期间，重复调用应返回 `OsStr` **原生表示**
///   相同的根路径；宿主需要换根时构造/替换 resolver 实例，不靠同实例隐式漂移。
/// - **infallible `PathBuf`**：端口不携带 IO/路径验证错误类型（G40 的错误面不倒灌
///   进零依赖契约）。
/// - **panic 属实现方违约**：trait 层无法在类型上禁 panic；实现方 panic 原样传播，
///   本端口不捕获、不转换。
///
/// # 原样传输 ≠ 可安全落盘（G12-D2）
///
/// 本端口只保证「实现方返回什么，边界就原样交出什么」——**不保证**返回路径存在、
/// 可写、绝对、规范化、无 symlink/junction、未被 mount 替换或处于沙箱内；
/// `Path::is_absolute` 只证路径形态，不等于 canonical 或抗 TOCTOU（symlink/junction、
/// 目录替换属文件系统层威胁模型）。绝对性校验、目录创建、权限与 symlink 行为属于
/// 消费边界（`skeleton_infra::logx`，G40/G41）：`init_with_file` 在任何文件系统
/// 副作用与全局订阅者状态之前拒绝非绝对根。hostile 输入（空、相对、`..`、NUL、
/// 非法字符、超长、平台非 Unicode/非 UTF-8）由实现方原样交出，不在本层清洗或拒绝。
///
/// # 原生路径保真（G12-D3）
///
/// `PathBuf` 是平台路径载体（Unix 非 UTF-8 字节 / Windows 非 Unicode 宽字符序列）。
/// 路径身份比较与稳定性断言一律用 `OsStr` 原生表示（`as_os_str` 相等），不用
/// `Path` 的组件归一比较冒充；`display()` / `to_string_lossy()` 只许用于诊断展示，
/// 不得用于身份比较或回写——lossy 替换不可逆（未配对代理项 → U+FFFD）。不要求
/// 路径为 UTF-8。
pub trait LogPathResolver: Send + Sync {
    /// 日志根目录；按日滚动文件 `log-YYYY-MM-DD.log` 落在其下。
    ///
    /// 行为契约（快速无副作用、实例内 `OsStr` 原生表示稳定、构造期 fail-fast）、
    /// 「原样传输 ≠ 可安全落盘」边界与原生保真规则见 trait 文档三节。不可解析时
    /// 的语义由实现自定——`skeleton_infra::logx::DefaultPathResolver` 在构造期
    /// 显式 Err，禁静默落 cwd。
    fn log_root(&self) -> std::path::PathBuf;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    struct FixedRoot(PathBuf);

    impl LogPathResolver for FixedRoot {
        fn log_root(&self) -> PathBuf {
            self.0.clone()
        }
    }

    // 契约面：实现自定义根逐字透传（dyn 注入形与 init_with_file 形参一致）。
    #[test]
    fn log_root_returns_impl_defined_root_verbatim() {
        let r = FixedRoot(PathBuf::from("Z:/logs"));
        let dyn_r: &dyn LogPathResolver = &r;
        assert_eq!(dyn_r.log_root(), Path::new("Z:/logs"));
    }

    // 对象安全与线程语义（Send + Sync，装配面可跨线程共享——Clock/EnvSource 先例）。
    #[test]
    fn resolver_objects_are_send_sync_dyn_safe() {
        fn assert_send_sync<T: Send + Sync + ?Sized>() {}
        assert_send_sync::<dyn LogPathResolver>();
        let boxed: Box<dyn LogPathResolver> = Box::new(FixedRoot(PathBuf::from("/tmp/log")));
        assert_eq!(boxed.log_root(), Path::new("/tmp/log"));
    }
}
