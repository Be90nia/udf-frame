//! G12-D1/D3 端口行为验收面（#288）：`skeleton::logpath::LogPathResolver` 的
//! 实例内稳定性、端口零副作用与原生保真证据。
//!
//! 与 `logpath_contract.rs`（verbatim 透传 + 装配面，GH #267 批次 A）分工：本文件
//! 钉 **D1 新契约**——同实例重复调用的 `OsStr` 原生表示稳定、端口调用自身不产生
//! 任何文件系统状态（显式副作用探针）——以及 **D3** 的 lossy 非身份实证。端口
//! 转发的分配增量锚（相对实现方自身 clone 为零）给 G12 分配维证据；吞吐臂归基准
//! 波次（预注册配对协议，本票不含）。
//!
//! 平台原生路径臂：Windows 非 Unicode（未配对代理项）本机实弹；unix 非 UTF-8
//! 字节臂镜像 `logpath_contract.rs` 的 cfg 对（CI 三平台验证，本机 Windows 不跑）。

use skeleton::logpath::LogPathResolver;
use std::path::PathBuf;

/// 测试替身：逐字回传构造期路径（同 `logpath_contract.rs` 的 VerbatimRoot 形）。
struct Stub(PathBuf);

impl LogPathResolver for Stub {
    fn log_root(&self) -> PathBuf {
        self.0.clone()
    }
}

// ═══ D1：同实例重复调用，OsStr 原生表示稳定 ═══

fn assert_stable_across_repeated_calls(root: PathBuf) {
    let r = Stub(root);
    let dyn_r: &dyn LogPathResolver = &r;
    let first = dyn_r.log_root();
    for i in 0..8 {
        let again = dyn_r.log_root();
        assert_eq!(
            again.as_os_str(),
            first.as_os_str(),
            "第 {i} 次重复调用漂移（原生 OsStr 表示必须逐字相同）"
        );
    }
}

#[test]
fn repeated_calls_on_same_instance_are_native_os_str_stable() {
    assert_stable_across_repeated_calls(PathBuf::from("plain/relative/root"));
    assert_stable_across_repeated_calls(PathBuf::from(r"C:\log"));

    // Windows 非 Unicode：未配对代理项（禁 lossy U+FFFD 往返的原生表示）。
    #[cfg(windows)]
    {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;
        assert_stable_across_repeated_calls(PathBuf::from(OsString::from_wide(&[
            0xD800, 0x006C, 0x006F, 0x0067,
        ])));
    }

    // unix 非 UTF-8 字节（CI 三平台验证面，本机 Windows 不编译不跑）。
    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        assert_stable_across_repeated_calls(PathBuf::from(OsString::from_vec(vec![
            0xFF, b'l', b'o', b'g',
        ])));
    }
}

// ═══ D1：端口调用自身的显式副作用探针 ═══

/// RAII 清理：即使断言失败也把探针路径复原（探针产物不入库）。
struct RemoveOnDrop(PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        if self.0.is_dir() {
            let _ = std::fs::remove_dir(&self.0);
        }
        if self.0.is_file() {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}

/// 显式副作用探针：端口调用（经 `&dyn`，同 `init_with_file` 形参）不创建任何
/// 目录/文件。实现方若自带副作用属实现方违约，不得归咎框架自动控制——契约测试
/// 只钉「端口自身零副作用」。
#[test]
fn port_call_itself_creates_no_filesystem_state() {
    let probe = RemoveOnDrop(
        PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("g12-port-probe-{}", std::process::id())),
    );
    assert!(!probe.0.exists(), "探针前置：路径必须不存在");
    let r = Stub(probe.0.clone());
    let dyn_r: &dyn LogPathResolver = &r;
    for _ in 0..4 {
        let _ = dyn_r.log_root();
    }
    assert!(
        !probe.0.exists(),
        "端口调用本身不得创建目录/文件：{:?}",
        probe.0
    );
}

// ═══ D3：lossy 只配诊断，不是路径身份 ═══

/// 未配对代理项经 `to_string_lossy` 往返后原生表示必变（U+FFFD 替换不可逆）——
/// 钉「禁 lossy 身份比较/回写」的实证面。
#[cfg(windows)]
#[test]
fn lossy_conversion_is_not_path_identity() {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    let raw = PathBuf::from(OsString::from_wide(&[0xD800, 0x006C]));
    let round_trip = PathBuf::from(raw.to_string_lossy().to_string());
    assert_ne!(
        round_trip.as_os_str(),
        raw.as_os_str(),
        "lossy 往返破坏原生表示（诊断展示可以，身份比较/回写禁止）"
    );
}

// ═══ 分配增量锚：端口转发相对实现方自身 clone 零额外分配 ═══
//
// 口径同 `lint_alloc.rs`（事件计数、本线程窗内、const TLS 门免分配）：事件就是
// 分配动作本身（alloc/alloc_zeroed/realloc 各计 1，瞬时生灭也计入）。增量比较
// （端口调用 vs 实现方 clone 基线）对 std 内部表示变化鲁棒：两侧同涨同落，差恒 0。

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct EventCounting;

thread_local! {
    static IN_WINDOW: Cell<bool> = const { Cell::new(false) };
    static EVENTS: Cell<usize> = const { Cell::new(0) };
}

fn record_event() {
    IN_WINDOW.with(|window| {
        if window.get() {
            EVENTS.with(|events| events.set(events.get() + 1));
        }
    });
}

// SAFETY: 纯转发 System，仅在窗内转发前累加本线程事件计数；null 原样透传（alloc 契约）。
unsafe impl GlobalAlloc for EventCounting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record_event();
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        record_event();
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        record_event();
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static COUNTING: EventCounting = EventCounting;

/// op 执行期的分配事件数（结果活到函数尾，drop 不进窗；只计本线程）。
///
/// 开窗前**清零**计数：EVENTS 是线程累计值，不清零则第二次窗读到的是历史累计
/// （首版实测：基线 1、第二次窗读 2 被误判「端口多一格分配」）。多窗测试必须
/// 每窗独立归零。
fn allocs<T>(op: impl FnOnce() -> T) -> usize {
    EVENTS.with(|events| events.set(0));
    IN_WINDOW.with(|window| window.set(true));
    // `_out` 绑定是承重的：结果必须活到闭窗**之后**才 drop（drop 不进窗口径）。
    let _out = op();
    IN_WINDOW.with(|window| window.set(false));
    EVENTS.with(Cell::get)
}

/// 仪器自检：窗内分配必须可见——防「分配器没挂上 / 门没开」的假绿（本文件的
/// 增量断言两侧同为 0 也照样绿，必须有一根真分配的阳性对照）。
#[test]
fn alloc_counter_sees_allocations_in_window() {
    let seen = allocs(|| {
        let v: Vec<u8> = Vec::with_capacity(64);
        v
    });
    assert_eq!(seen, 1, "窗内 Vec::with_capacity 必须计 1 次事件");
}

#[test]
fn port_forwarding_adds_no_allocations_beyond_the_stub_clone() {
    let r = Stub(PathBuf::from("anchor/root/path"));

    // 实现方自身成本基线：一次 clone。
    let baseline = allocs(|| {
        let _ = r.0.clone();
    });

    let dyn_r: &dyn LogPathResolver = &r;
    let through_port = allocs(|| {
        let _ = dyn_r.log_root();
    });

    assert_eq!(
        through_port, baseline,
        "端口转发只做实现方自己的 clone（+虚调用），零额外分配：port={through_port} baseline={baseline}"
    );
}
