//! G46 AllocSite 真实 bump on/off 成本配对测量（issue #333 预注册执行）。
//!
//! 独立 consumer 调用公开 API：`AllocSite::bump` 不复制不重写。
//! 四状态臂（G-off / S-off / On / RMW 诊断）× t{1,4,16} × {shared, iso}；
//! 状态切换只在计时区间外；每臂同固定批量（criterion 自适应 iters 被忽略，
//! per-sample ns/bump = 样本耗时 / FIXED_N，由 analyze.py 统一换算）。
//!
//! 调用形态：`g46bench.exe --bench <id> --noplot`，id = `<arm>_t<n>_<mode>`。
//! 计量校验模式：`GH333_ALLOC_CHECK=1 g46bench.exe`（验证 bump 环 alloc/op == 0）。

use std::alloc::{GlobalAlloc, System};
use std::env;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use criterion::Criterion;
use skeleton_infra::alloc_site::{set_global_enabled, AllocSite};

// ---------- 站点与计数器（夹具侧分离行填充；产品 AllocSite 零改动） ----------

static SHARED_SITE: AllocSite = AllocSite::new("g46_shared");

/// 分离行：站点间隔 ≥64B（AllocSite 本体 32B 相邻必蹭行，不垫片 iso 臂不成立）。
#[repr(C)]
struct IsoSite {
    site: AllocSite,
    _pad: [u64; 8],
}
impl IsoSite {
    const fn new(name: &'static str) -> Self {
        Self {
            site: AllocSite::new(name),
            _pad: [0; 8],
        }
    }
}
static ISO_SITES: [IsoSite; 16] = [
    IsoSite::new("g46_iso_00"),
    IsoSite::new("g46_iso_01"),
    IsoSite::new("g46_iso_02"),
    IsoSite::new("g46_iso_03"),
    IsoSite::new("g46_iso_04"),
    IsoSite::new("g46_iso_05"),
    IsoSite::new("g46_iso_06"),
    IsoSite::new("g46_iso_07"),
    IsoSite::new("g46_iso_08"),
    IsoSite::new("g46_iso_09"),
    IsoSite::new("g46_iso_10"),
    IsoSite::new("g46_iso_11"),
    IsoSite::new("g46_iso_12"),
    IsoSite::new("g46_iso_13"),
    IsoSite::new("g46_iso_14"),
    IsoSite::new("g46_iso_15"),
];

static RMW_SHARED: AtomicU64 = AtomicU64::new(0);

#[repr(C)]
struct IsoRmw {
    c: AtomicU64,
    _pad: [u64; 7],
}
static ISO_RMW: [IsoRmw; 16] = [
    IsoRmw { c: AtomicU64::new(0), _pad: [0; 7] },
    IsoRmw { c: AtomicU64::new(0), _pad: [0; 7] },
    IsoRmw { c: AtomicU64::new(0), _pad: [0; 7] },
    IsoRmw { c: AtomicU64::new(0), _pad: [0; 7] },
    IsoRmw { c: AtomicU64::new(0), _pad: [0; 7] },
    IsoRmw { c: AtomicU64::new(0), _pad: [0; 7] },
    IsoRmw { c: AtomicU64::new(0), _pad: [0; 7] },
    IsoRmw { c: AtomicU64::new(0), _pad: [0; 7] },
    IsoRmw { c: AtomicU64::new(0), _pad: [0; 7] },
    IsoRmw { c: AtomicU64::new(0), _pad: [0; 7] },
    IsoRmw { c: AtomicU64::new(0), _pad: [0; 7] },
    IsoRmw { c: AtomicU64::new(0), _pad: [0; 7] },
    IsoRmw { c: AtomicU64::new(0), _pad: [0; 7] },
    IsoRmw { c: AtomicU64::new(0), _pad: [0; 7] },
    IsoRmw { c: AtomicU64::new(0), _pad: [0; 7] },
    IsoRmw { c: AtomicU64::new(0), _pad: [0; 7] },
];

// ---------- 计数分配器（恒装；环内零分配 ⇒ 计时零扰动，check 模式出报告） ----------

static ALLOCS: AtomicUsize = AtomicUsize::new(0);
static DEALLOCS: AtomicUsize = AtomicUsize::new(0);

struct Counting;
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: std::alloc::Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        System.alloc(l)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: std::alloc::Layout) {
        DEALLOCS.fetch_add(1, Ordering::Relaxed);
        System.dealloc(p, l)
    }
}
#[global_allocator]
static GLOBAL: Counting = Counting;

// ---------- 臂 / 配置 ----------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Arm {
    On,
    Soff,
    Goff,
    Rmw,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Shared,
    Iso,
}

fn parse_id(id: &str) -> (Arm, usize, Mode) {
    let parts: Vec<&str> = id.split('_').collect();
    assert_eq!(parts.len(), 3, "id 形如 <arm>_t<n>_<mode>: {id}");
    let arm = match parts[0] {
        "on" => Arm::On,
        "soff" => Arm::Soff,
        "goff" => Arm::Goff,
        "rmw" => Arm::Rmw,
        other => panic!("未知臂 {other}"),
    };
    let t: usize = parts[1]
        .strip_prefix('t')
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("线程段 {}", parts[1]));
    let mode = match parts[2] {
        "shared" => Mode::Shared,
        "iso" => Mode::Iso,
        other => panic!("未知模式 {other}"),
    };
    assert!([1, 4, 16].contains(&t), "t 仅 1/4/16: {t}");
    (arm, t, mode)
}

/// 固定批量（总 bump 数/样本；同 config 各臂一致——预注册 §二）。
fn fixed_n(t: usize) -> usize {
    match t {
        1 => 4_000_000,
        4 => 1_000_000,
        16 => 400_000,
        _ => unreachable!(),
    }
}

/// 状态切换：只在计时区间外（本函数在 criterion 声明前调用一次）。
fn apply_state(arm: Arm) {
    match arm {
        Arm::On => {
            set_global_enabled(true);
            set_sites(true);
        }
        Arm::Soff => {
            set_global_enabled(true);
            set_sites(false);
        }
        Arm::Goff => {
            set_global_enabled(false);
            set_sites(true);
        }
        Arm::Rmw => {} // 诊断臂不依赖闸；保持生产态（两闸全开）作背景
    }
}

fn set_sites(on: bool) {
    SHARED_SITE.set_enabled(on);
    for s in &ISO_SITES {
        s.site.set_enabled(on);
    }
}

// ---------- 受控放行闸 + 计时批量 ----------

/// t 线程全部泊车后才起表：spawn/集结在计时外；闸状态化（无丢失唤醒窗口）。
struct Gate {
    arrived: Arc<(Mutex<usize>, Condvar)>,
    go: Arc<(Mutex<bool>, Condvar)>,
}

impl Gate {
    fn new() -> Self {
        Self {
            arrived: Arc::new((Mutex::new(0), Condvar::new())),
            go: Arc::new((Mutex::new(false), Condvar::new())),
        }
    }
    fn wait_all_arrived(&self, t: usize) {
        let (m, cv) = &*self.arrived;
        let mut n = m.lock().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while *n < t {
            let now = Instant::now();
            assert!(now < deadline, "线程集结超时：{}/{}", *n, t);
            let (n2, _) = cv.wait_timeout(n, deadline - now).unwrap();
            n = n2;
        }
    }
    fn release(&self) {
        let (m, cv) = &*self.go;
        *m.lock().unwrap() = true;
        cv.notify_all();
    }
}

fn bump_loop(arm: Arm, mode: Mode, slot: usize, per: usize) {
    match (arm, mode) {
        (Arm::Rmw, Mode::Shared) => {
            for _ in 0..per {
                RMW_SHARED.fetch_add(1, Ordering::Relaxed);
            }
        }
        (Arm::Rmw, Mode::Iso) => {
            for _ in 0..per {
                ISO_RMW[slot].c.fetch_add(1, Ordering::Relaxed);
            }
        }
        (_, Mode::Shared) => {
            let s = &SHARED_SITE;
            for _ in 0..per {
                s.bump();
            }
        }
        (_, Mode::Iso) => {
            let s = &ISO_SITES[slot].site;
            for _ in 0..per {
                s.bump();
            }
        }
    }
}

/// 一个计时批量：返回从全量放行到全部线程汇合的墙钟。
/// criterion 传入的 iters 被刻意忽略（每臂同固定批量，见 prereg）。
fn run_batch(arm: Arm, mode: Mode, t: usize, n: usize) -> Duration {
    let per = n / t;
    let gate = Gate::new();
    let mut handles = Vec::with_capacity(t);
    for i in 0..t {
        let arrived = Arc::clone(&gate.arrived);
        let go = Arc::clone(&gate.go);
        handles.push(thread::spawn(move || {
            {
                let (m, cv) = &*arrived;
                let mut c = m.lock().unwrap();
                *c += 1;
                cv.notify_all();
            }
            {
                let (m, cv) = &*go;
                let mut g = m.lock().unwrap();
                while !*g {
                    g = cv.wait(g).unwrap();
                }
            }
            bump_loop(arm, mode, i, per);
        }));
    }
    gate.wait_all_arrived(t);
    let t0 = Instant::now();
    gate.release();
    for h in handles {
        h.join().unwrap();
    }
    t0.elapsed()
}

// ---------- alloc/op 校验（GH333_ALLOC_CHECK=1，独立于计时跑） ----------

fn alloc_check() {
    let mut bad = false;
    for (arm, name) in [
        (Arm::On, "on"),
        (Arm::Soff, "soff"),
        (Arm::Goff, "goff"),
        (Arm::Rmw, "rmw"),
    ] {
        apply_state(arm);
        let t = 1;
        let per = 200_000;
        let gate = Gate::new();
        let arrived = Arc::clone(&gate.arrived);
        let go = Arc::clone(&gate.go);
        let h = thread::spawn(move || {
            {
                let (m, cv) = &*arrived;
                let mut c = m.lock().unwrap();
                *c += 1;
                cv.notify_all();
            }
            {
                let (m, cv) = &*go;
                let mut g = m.lock().unwrap();
                while !*g {
                    g = cv.wait(g).unwrap();
                }
            }
            bump_loop(arm, Mode::Shared, 0, per)
        });
        gate.wait_all_arrived(t);
        let a0 = ALLOCS.load(Ordering::SeqCst);
        let d0 = DEALLOCS.load(Ordering::SeqCst);
        gate.release();
        h.join().unwrap();
        let a1 = ALLOCS.load(Ordering::SeqCst);
        let d1 = DEALLOCS.load(Ordering::SeqCst);
        let (da, dd) = (a1 - a0, d1 - d0);
        println!("alloc_check arm={name} bumps={per} allocs={da} deallocs={dd}");
        // 断言口径=bump 环零分配（allocs 严格 0）。deallocs 为线程收尾
        // （join 拆 spawn 包，随 t 而非随 bump 数），恒定跨臂，只记录不判红。
        if da != 0 {
            bad = true;
        }
    }
    if bad {
        eprintln!("alloc_check FAIL: 环内出现非零分配");
        std::process::exit(2);
    }
    println!("alloc_check PASS: 4 臂环内 allocs=0（deallocs=线程收尾，非环内）");
}

// ---------- main ----------

fn main() {
    if env::var("GH333_ALLOC_CHECK").is_ok() {
        alloc_check();
        return;
    }
    let args: Vec<String> = env::args().collect();
    let id = args
        .iter()
        .position(|a| a == "--bench")
        .and_then(|i| args.get(i + 1))
        .cloned()
        .unwrap_or_else(|| panic!("用法: g46bench --bench <arm>_t<n>_<mode> --noplot"));
    let (arm, t, mode) = parse_id(&id);
    apply_state(arm);
    let n = fixed_n(t);
    let mut c = Criterion::default()
        .configure_from_args()
        .sample_size(50)
        .warm_up_time(Duration::from_millis(50))
        .measurement_time(Duration::from_secs(1));
    c.bench_function(&id, |b| {
        b.iter_custom(|_iters| run_batch(arm, mode, t, n))
    });
}
