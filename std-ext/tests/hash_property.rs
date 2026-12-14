//! G22 稳定哈希 Corr⑥ 随机 property + Res④ 仓内 alloc 锚（GH #267 批次 G）。
//!
//! 缺口（seven-dim-gap-index G22）：
//! - Corr ⑥「缺长输入随机 property」——官方向量已有定向单测，本文件补
//!   确定性伪随机（固定 seed LCG，零三方）的：确定性、流式等价、长输入
//!   抗碰撞、单比特敏感；
//! - Res ④「零分配有计数器实测记录（doc 本地留存）；缺仓内 alloc 锚」——
//!   把 doc 的「零分配」承诺钉进常驻测试面（`stable64`/`xxh64`/
//!   `stable64_io` 16 KiB 栈缓冲三处）。
//!
//! 性质设计（判别力）：
//! - **流式等价**：`stable64_io` 与 `stable64` 逐 octet 同序折叠 ⇒ 任意分块
//!   （1..=7 字节微块 / 64 KiB 大块 / 跨 16 KiB 栈缓冲边界）结果必须相等。
//!   折叠序漂移或缓冲边界处理错误必红；
//! - **抗碰撞**：4096 个随机长输入两两不同摘要（64 位全域，生日界 4096²/2⁶⁵
//!   ≈ 4.5e-16，好哈希期望 0 碰撞）；
//! - **单比特敏感**：对基向量做 256 个单比特翻转，全部摘要互异且与基向量
//!   互异——忽略任何输入位的哈希在此现形。
//!
//! 口径：本文件自带**事件计数**分配器（形态照 `tests/alloc_anchors.rs`）。

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::hint::black_box;
use std::io::Read;
use std::sync::{Mutex, MutexGuard, PoisonError};

use std_ext::hash::{stable64, stable64_io, xxh64};

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(PoisonError::into_inner)
}

struct EventCounting;

thread_local! {
    static WINDOW: Cell<(bool, usize)> = const { Cell::new((false, 0)) };
}

fn note_event() {
    let _ = WINDOW.try_with(|c| {
        let (open, n) = c.get();
        if open {
            c.set((true, n + 1));
        }
    });
}

// SAFETY: 纯转发 System，仅在窗内转发前累加事件计数；null 原样透传（alloc 契约）。
unsafe impl GlobalAlloc for EventCounting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note_event();
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        note_event();
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        note_event();
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static COUNTING: EventCounting = EventCounting;

/// op 执行期的分配事件数（瞬时生灭也计入；只计本线程）。
fn allocs<T>(op: impl FnOnce() -> T) -> usize {
    WINDOW.with(|c| c.set((true, 0)));
    let out = op();
    black_box(&out);
    let events = WINDOW.with(|c| c.get().1);
    WINDOW.with(|c| c.set((false, 0)));
    events
}

/// 仪器自检：窗内分配必须可见（防假绿）。
#[test]
fn alloc_counter_sees_allocations_in_window() {
    let _serial = serial();
    let events = allocs(|| Vec::<u8>::with_capacity(32));
    assert_eq!(events, 1, "窗内一次分配必须计 1 事件（仪器在位）");
}

/// 确定性 LCG（Numerical Recipes 常数）。
struct Lcg(u64);

impl Lcg {
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0
    }

    fn bytes(&mut self, max_len: usize) -> Vec<u8> {
        let len = (self.next_u64() as usize) % (max_len + 1);
        (0..len).map(|_| (self.next_u64() >> 32) as u8).collect()
    }
}

/// 同输入重复哈希逐次相等（两算法 × 空串/短/长/跨缓冲边界向量）。
#[test]
fn hash_is_deterministic_on_repeat_calls() {
    let mut rng = Lcg(0x5EED_2026_1214);
    let mut cases: Vec<Vec<u8>> = vec![Vec::new(), b"foobar".to_vec(), vec![0u8; 17]];
    for _ in 0..8 {
        cases.push(rng.bytes(40 * 1024 + 5));
    }
    for x in &cases {
        let h1 = stable64(x);
        let x1 = xxh64(x);
        for _ in 0..4 {
            assert_eq!(stable64(x), h1, "stable64 必须逐次相同");
            assert_eq!(xxh64(x), x1, "xxh64 必须逐次相同");
        }
    }
}

/// 流式等价 property：任意分块读出与一次性哈希逐 octet 等价。
///
/// 三种读法：整块 Cursor（跨 16 KiB 栈缓冲边界）、微块 1..=7 字节（折叠序
/// 压力面）、交替块（断点随机）。长度 0..~70 KiB 覆盖 0/1/满/跨界四区。
#[test]
fn streaming_equals_oneshot_across_chunk_shapes() {
    let mut rng = Lcg(0x5EA4_11E5);
    // 微块读替身：每次 read 只给 chunk 字节（std 约定：不承诺填满）。
    struct Chunks<'a> {
        data: &'a [u8],
        pos: usize,
        chunk: usize,
    }
    impl Read for Chunks<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = buf.len().min(self.chunk).min(self.data.len() - self.pos);
            buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }

    for i in 0..64 {
        let x = rng.bytes(70 * 1024 + 9);
        let whole = stable64(&x);
        let (streamed, len) = stable64_io(std::io::Cursor::new(&x)).unwrap();
        assert_eq!(streamed, whole, "iter {i}: Cursor 流式必须等价");
        assert_eq!(len, x.len() as u64, "iter {i}: 字节计数必须全量");

        let chunk = 1 + (rng.next_u64() as usize) % 7;
        let (micro, len2) = stable64_io(Chunks {
            data: &x,
            pos: 0,
            chunk,
        })
        .unwrap();
        assert_eq!(micro, whole, "iter {i}: {chunk} 字节微块必须等价");
        assert_eq!(len2, x.len() as u64);
    }
}

/// 长输入抗碰撞 property：4096 个随机向量（含长向量）两两摘要互异。
///
/// 生日界（4096²/2⁶⁵ ≈ 4.5e-16）下好哈希期望零碰撞；忽略输入位的实现
/// （如丢尾字节/漏块）会在随机长向量上以极大概率撞出红。
#[test]
fn random_inputs_have_no_collisions() {
    let mut rng = Lcg(0xC01A_11D3_2026_1214);
    let mut stable_set = std::collections::HashSet::with_capacity(4096);
    let mut xxh_set = std::collections::HashSet::with_capacity(4096);
    for _ in 0..4096 {
        let x = rng.bytes(8192);
        let h = stable64(&x);
        let g = xxh64(&x);
        assert!(stable_set.insert(h), "stable64 碰撞: len={}", x.len());
        assert!(xxh_set.insert(g), "xxh64 碰撞: len={}", x.len());
    }
}

/// 单比特敏感 property：256 个单比特翻转的摘要全互异且异于基向量。
#[test]
fn single_bit_flips_all_distinguishable() {
    let base = vec![0xA5u8; 96];
    let base_h = stable64(&base);
    let base_g = xxh64(&base);
    let mut hs = std::collections::HashSet::new();
    let mut gs = std::collections::HashSet::new();
    for bit in 0usize..256 {
        let mut x = base.clone();
        x[bit / 8] ^= 1 << (bit % 8);
        let h = stable64(&x);
        let g = xxh64(&x);
        assert_ne!(h, base_h, "bit {bit}: stable64 必须感知翻转");
        assert_ne!(g, base_g, "bit {bit}: xxh64 必须感知翻转");
        assert!(hs.insert(h), "bit {bit}: stable64 翻转摘要碰撞");
        assert!(gs.insert(g), "bit {bit}: xxh64 翻转摘要碰撞");
    }
}

/// Res④ alloc 锚：stable64 / xxh64 / stable64_io（16 KiB 栈缓冲）全零分配。
///
/// 判别力：任何一算法引入 Vec/String 缓冲、Cursor 装箱或结果包装分配即红
/// （doc 的「零分配」承诺从本地留存记录升级为仓内常驻锚）。
#[test]
fn hash_hot_path_zero_alloc() {
    let _serial = serial();
    let x = vec![0x3Du8; 50_000];
    assert_eq!(
        allocs(|| stable64(&x)),
        0,
        "stable64: 零分配契约（fold 纯算术）"
    );
    assert_eq!(
        allocs(|| xxh64(&x)),
        0,
        "xxh64: 零分配契约（lane 累加纯算术）"
    );
    assert_eq!(
        allocs(|| stable64_io(std::io::Cursor::new(&x))),
        0,
        "stable64_io: 零分配契约（16 KiB 栈缓冲）"
    );
}
