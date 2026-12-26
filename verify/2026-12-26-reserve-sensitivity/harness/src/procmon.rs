//! 进程表快照（Windows CreateToolhelp32Snapshot 直读；非 Windows 回退 tasklist 文本）。
//! 逐行照抄 verify/2026-12-26-phase3-factorial/harness/src/procmon.rs（范式源
//! verify/2026-12-26-trackr-reverify/harness/src/procmon.rs）。
#[cfg(windows)]
mod imp {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    #[repr(C)]
    struct ProcessEntry32W {
        dw_size: u32,
        cnt_usage: u32,
        th32_process_id: u32,
        th32_default_heap_id: usize,
        th32_module_id: usize,
        cnt_threads: u32,
        th32_parent_process_id: u32,
        pc_pri_class_base: i32,
        dw_flags: u32,
        sz_exe_file: [u16; 260],
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateToolhelp32Snapshot(dw_flags: u32, th32_process_id: u32) -> isize;
        fn Process32FirstW(h_snapshot: isize, lppe: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(h_snapshot: isize, lppe: *mut ProcessEntry32W) -> i32;
        fn CloseHandle(h_object: isize) -> i32;
    }

    pub fn process_counts() -> (usize, usize) {
        unsafe {
            let h = CreateToolhelp32Snapshot(0x0000_0002, 0);
            if h == -1 || h == 0 {
                return (usize::MAX, usize::MAX);
            }
            let mut pe: ProcessEntry32W = std::mem::zeroed();
            pe.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;
            let mut rustcs = 0usize;
            let mut cargos = 0usize;
            if Process32FirstW(h, &mut pe) != 0 {
                loop {
                    let end = pe.sz_exe_file.iter().position(|&c| c == 0).unwrap_or(260);
                    let name = OsString::from_wide(&pe.sz_exe_file[..end])
                        .to_string_lossy()
                        .to_ascii_lowercase();
                    if name == "rustc.exe" {
                        rustcs += 1;
                    }
                    if name == "cargo.exe" {
                        cargos += 1;
                    }
                    if Process32NextW(h, &mut pe) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(h);
            (rustcs, cargos)
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn process_counts() -> (usize, usize) {
        super::tasklist_counts()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ProcSnapshot {
    pub rustc: usize,
    pub cargo: usize,
}

pub fn snapshot() -> ProcSnapshot {
    let (rustc, cargo) = imp::process_counts();
    ProcSnapshot { rustc, cargo }
}

/// 纯 `tasklist` 文本兜底（契约口径：轮级快照不走管道）。
pub fn tasklist_counts() -> (usize, usize) {
    let out = std::process::Command::new("tasklist")
        .output()
        .expect("tasklist invocation");
    let text = String::from_utf8_lossy(&out.stdout).to_ascii_lowercase();
    (
        text.match_indices("rustc.exe").count(),
        text.match_indices("cargo.exe").count(),
    )
}

/// 子进程 RSS 采样（PREREG §3：报告列，不设门）。
///
/// 父进程侧对子进程 PID 按 `rss_poll_ms` 轮询 working set，取运行期峰值（KB）。
/// 0 = 未捕获（首采样前进程已退出，或非 Windows 平台无实现）——0 是显式哨兵值，
/// summarize 按此报告 Not captured，不冒充测量值。
#[cfg(windows)]
mod rss {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    /// PROCESS_MEMORY_COUNTERS（psapi 布局；只用到 working_set_size）。
    #[repr(C)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> isize;
        fn K32GetProcessMemoryInfo(
            process: isize,
            process_memory_counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
        fn CloseHandle(object: isize) -> i32;
    }

    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    /// 单次读 working set（字节）；进程不存在/权限拒绝 = None。
    pub fn working_set_bytes(pid: u32) -> Option<usize> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h == 0 || h == -1 {
                return None;
            }
            let mut pmc: ProcessMemoryCounters = std::mem::zeroed();
            pmc.cb = std::mem::size_of::<ProcessMemoryCounters>() as u32;
            let ok = K32GetProcessMemoryInfo(h, &mut pmc, pmc.cb) != 0;
            CloseHandle(h);
            if ok { Some(pmc.working_set_size) } else { None }
        }
    }

    /// 采样峰值 working set 的轮询线程句柄（stop 置位后收峰值）。
    pub struct RssSampler {
        stop: Arc<AtomicBool>,
        handle: Option<JoinHandle<u64>>,
    }

    impl RssSampler {
        pub fn spawn(pid: u32, poll_ms: u64) -> Self {
            let stop = Arc::new(AtomicBool::new(false));
            let stop_t = Arc::clone(&stop);
            let handle = thread::spawn(move || {
                let mut peak = 0usize;
                while !stop_t.load(Ordering::Relaxed) {
                    if let Some(ws) = working_set_bytes(pid) {
                        peak = peak.max(ws);
                    }
                    thread::sleep(Duration::from_millis(poll_ms));
                }
                // 收尾再采一次：轮询间隔内退出的短轮也可能已抓到样本。
                if let Some(ws) = working_set_bytes(pid) {
                    peak = peak.max(ws);
                }
                (peak / 1024) as u64
            });
            Self {
                stop,
                handle: Some(handle),
            }
        }

        /// 停采样并取峰值 KB（0 = 未捕获）。
        pub fn finish(self) -> u64 {
            self.stop.store(true, Ordering::Relaxed);
            self.handle
                .map(|h| h.join().expect("rss sampler join"))
                .unwrap_or(0)
        }
    }
}

#[cfg(not(windows))]
mod rss {
    /// 非 Windows 无实现：PREREG §3 明示 0 = Not captured。
    pub struct RssSampler;

    impl RssSampler {
        pub fn spawn(_pid: u32, _poll_ms: u64) -> Self {
            Self
        }

        pub fn finish(self) -> u64 {
            0
        }
    }
}

pub use rss::RssSampler;
