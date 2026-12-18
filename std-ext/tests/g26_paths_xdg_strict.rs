//! G26-D1 XDG strict 策略的 env 面锁定：HOME 缺失/相对 × 绝对 XDG 值 ⇒ None
//!（stricter-than-spec fail-closed 拍板，home_required；纯核矩阵在 src/paths.rs
//! 单测，本文件钉真实 env 接线面）。Windows 面 XDG 恒 None（既有
//! tests/paths_xdg.rs 已钉），故本矩阵仅 Unix 可达。
//!
//! env 是进程单例：本文件 SERIAL 串行闸 + EnvGuard 留存/Drop 恢复（与
//! tests/paths_xdg.rs 同形 armor；两文件是独立测试二进制，互不竞争）。

#[cfg(unix)]
mod xdg_strict {
    use std::ffi::OsString;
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
    fn home_absent_with_absolute_xdg_is_none() {
        let _s = serial();
        let _hg = EnvGuard::save("HOME");
        let _cg = EnvGuard::save("XDG_CONFIG_HOME");
        std::env::remove_var("HOME");
        std::env::set_var("XDG_CONFIG_HOME", "/xdg-strict-abs/cfg");
        // G26-D1 拍板：home_required——绝对 XDG 值也因 HOME 缺失被拒
        //（fail-closed，非 spec-compliant；改语义需新拍板，禁隐式变更）
        assert_eq!(config_dir(), None);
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
