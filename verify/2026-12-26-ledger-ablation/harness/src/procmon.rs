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
