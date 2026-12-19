//! G26-D1 XDG strict 策略的 env 面锁定：家锚不可解析 × 绝对 XDG 值 ⇒ None
//!（stricter-than-spec fail-closed 拍板，home_required；纯核矩阵在 src/paths.rs
//! 单测，本文件钉真实 env 接线面）。Windows 面 XDG 恒 None（既有
//! tests/paths_xdg.rs 已钉），故本矩阵仅 Unix 可达。
//!
//! env 是进程单例：本文件 SERIAL 串行闸 + EnvGuard 留存/Drop 恢复（与
//! tests/paths_xdg.rs 同形 armor；两文件是独立测试二进制，互不竞争）。

#[cfg(unix)]
mod xdg_strict {
    use std::ffi::OsString;
    use std::path::PathBuf;
    use std::sync::{Mutex, MutexGuard};

    use std_ext::paths::config_dir;

    static SERIAL: Mutex<()> = Mutex::new(());

    fn serial() -> MutexGuard<'static, ()> {
        SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// env 守卫：构造留存原值、Drop 恢复。
    struct EnvGuard {
        var: &'static str,
        saved: Option<OsString>,
    }

    impl EnvGuard {
        fn save(var: &'static str) -> Self {
            Self {
                var,
                saved: std::env::var_os(var),
            }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match self.saved.take() {
                Some(v) => std::env::set_var(self.var, v),
                None => std::env::remove_var(self.var),
            }
        }
    }

    #[test]
    fn home_absent_falls_back_then_absolute_xdg_wins() {
        let _s = serial();
        let _hg = EnvGuard::save("HOME");
        let _cg = EnvGuard::save("XDG_CONFIG_HOME");
        std::env::remove_var("HOME");
        std::env::set_var("XDG_CONFIG_HOME", "/xdg-strict-abs/cfg");
        // HOME 缺失 ≠ 家锚不可解析：Unix 解析链 $HOME → getpwuid_r 回退
        //（src/paths.rs 平台解析 doc 锚定，CI Linux 回退恒可解析）。家锚有效
        // 时绝对 XDG 值按 spec 生效——None 只在家锚不可解析（缺失且回退不可
        // 用、或家锚相对）时出现（D1 home_required 的准确语义）。
        assert_eq!(config_dir(), Some(PathBuf::from("/xdg-strict-abs/cfg")));
    }

    #[test]
    fn home_relative_with_absolute_xdg_is_none() {
        let _s = serial();
        let _hg = EnvGuard::save("HOME");
        let _cg = EnvGuard::save("XDG_CONFIG_HOME");
        std::env::set_var("HOME", "relative/home");
        std::env::set_var("XDG_CONFIG_HOME", "/xdg-strict-abs/cfg");
        assert_eq!(config_dir(), None, "相对家锚即使 XDG 值为绝对也不出路径");
    }
}
