#![cfg(feature = "json")]
//! G25-D2 Reader 全路径峰值分配：input buffer 也在窗内，input / stripped /
//! Value tree 三块分开统计。核心锚=无注释 Tolerant 与 Strict 全路径分配
//! **逐字节相等**（零拷贝快路径生效，不为 no-comment 多付一个输入级缓冲）；
//! 注释路径的增量有下界（第二缓冲可见）与上界（≤ 单个输入级缓冲 + Value，
//! 抓「注释路径复制两份」病态）。宽松结构闸口径；绝对锚归基准波次（#260 模式）。
//!
//! 分配口径同 `tests/json_strip_bounded.rs`：本文件自带字节计数分配器，只计
//! **窗内本线程**分配（const TLS 门）；`realloc` 按新尺寸计，读数是上界。

mod reader_peak {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;
    use std::hint::black_box;
    use std::io::{Cursor, Read};

    use std_ext::json::{JsonMode, MAX_INPUT_BYTES, decode};

    struct ByteCounting;

    thread_local! {
        static WINDOW: Cell<(bool, usize)> = const { Cell::new((false, 0)) };
    }

    fn note(bytes: usize) {
        let _ = WINDOW.try_with(|c| {
            let (open, n) = c.get();
            if open {
                c.set((true, n + bytes));
            }
        });
    }

    // SAFETY: 纯转发 System，仅在窗内转发前累加字节数；null 原样透传（alloc 契约）。
    unsafe impl GlobalAlloc for ByteCounting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            note(layout.size());
            unsafe { System.alloc(layout) }
        }
        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            note(layout.size());
            unsafe { System.alloc_zeroed(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }
        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            note(new_size);
            unsafe { System.realloc(ptr, layout, new_size) }
        }
    }

    #[global_allocator]
    static COUNTING: ByteCounting = ByteCounting;

    /// op 执行期窗内本线程申请的总字节数（瞬时生灭计入；结果活到函数尾）。
    fn alloc_bytes<T>(op: impl FnOnce() -> T) -> usize {
        WINDOW.with(|c| c.set((true, 0)));
        let out = op();
        black_box(&out);
        let bytes = WINDOW.with(|c| c.get().1);
        WINDOW.with(|c| c.set((false, 0)));
        bytes
    }

    #[test]
    fn alloc_counter_sees_window_allocations() {
        let bytes = alloc_bytes(|| Vec::<u8>::with_capacity(32));
        assert_eq!(bytes, 32, "窗内 32 字节分配必须计 32（仪器在位）");
    }

    const KIB: usize = 1024;

    /// reader 读缓冲的独立计量（与 decode 内部 read_to_string 同形操作）。
    fn read_buf_bytes(input: &[u8]) -> usize {
        alloc_bytes(|| {
            let mut buf = String::new();
            Cursor::new(input)
                .take(MAX_INPUT_BYTES as u64 + 1)
                .read_to_string(&mut buf)
                .unwrap();
            black_box(buf);
        })
    }

    fn doc(payload: &str) -> String {
        format!("{{\"s\":\"{payload}\"}}")
    }

    /// G25-D2 核心锚：无注释 Tolerant 与 Strict 全路径分配逐字节相等——
    /// 零拷贝借用快路径生效；并分开报告 input buffer 与 Value tree 分量。
    #[test]
    fn reader_no_comment_tolerant_matches_strict_allocation_exactly() {
        for size in [512 * KIB, 8 * 1024 * KIB] {
            let input = doc(&"a".repeat(size - doc("").len()));
            assert_eq!(input.len(), size);
            let strict =
                alloc_bytes(|| decode(Cursor::new(input.as_bytes()), JsonMode::Strict).unwrap());
            let tolerant =
                alloc_bytes(|| decode(Cursor::new(input.as_bytes()), JsonMode::Tolerant).unwrap());
            assert_eq!(
                tolerant, strict,
                "无注释输入两模式全路径分配必须逐字节相等（size={size}；\
                 不等=快路径失效，no-comment 多付了一个输入级缓冲）"
            );
            // 分量分开统计：input buffer（读缓冲）与 Value tree（serde_json 底座）
            let read_buf = read_buf_bytes(input.as_bytes());
            let value_tree = strict - read_buf;
            assert!(
                read_buf >= size,
                "读缓冲计量必须覆盖输入长度（read_buf={read_buf}, size={size}）"
            );
            assert!(value_tree > 0, "Value tree 分量必须非零（size={size}）");
            println!("size={size}: input_buf≈{read_buf}B value_tree≈{value_tree}B total={strict}B");
        }
    }

    /// 注释密集路径：第二缓冲（stripped）成本可见且有上界。
    #[test]
    fn reader_comment_heavy_pays_second_buffer_with_bounded_cost() {
        let size = 512 * KIB;
        let shell = doc("").len();
        let input = doc(&"a".repeat(size - shell));
        assert_eq!(input.len(), size);

        // 注释密集输入：值后铺两种注释形（无换行→替换一空格；带换行→保留换行）
        let mut comment_heavy = input.clone();
        comment_heavy.pop(); // 去收尾 `}`
        comment_heavy.push_str("/*c*/");
        for _ in 0..(size / 12) {
            comment_heavy.push_str("/*\nc*/");
        }
        comment_heavy.push('}');
        assert!(comment_heavy.len() > size && comment_heavy.len() <= MAX_INPUT_BYTES);

        let read_buf = read_buf_bytes(comment_heavy.as_bytes());
        let value_nocomment =
            alloc_bytes(|| decode(Cursor::new(input.as_bytes()), JsonMode::Strict).unwrap())
                - read_buf_bytes(input.as_bytes());
        let tolerant = alloc_bytes(|| {
            decode(Cursor::new(comment_heavy.as_bytes()), JsonMode::Tolerant).unwrap()
        });

        // 下界：增量必须覆盖 stripped + Value（比只付读缓冲的基线多一份缓冲）
        assert!(
            tolerant > read_buf + value_nocomment,
            "注释路径必须多付剥离缓冲（tolerant={tolerant}, read_buf={read_buf}, value≈{value_nocomment}）"
        );
        // 上界：增量 ≤ stripped 上界（=输入长度）+ Value（同形状）+ 松弛——
        // 抓「注释路径复制两份输入」病态
        assert!(
            tolerant - read_buf - value_nocomment <= comment_heavy.len() + 1024,
            "剥离缓冲上界=输入长度（增量 {} 超 bound {}）",
            tolerant - read_buf - value_nocomment,
            comment_heavy.len() + 1024
        );
        println!(
            "comment-heavy size={}: read_buf={read_buf}B stripped+value={}B total={tolerant}B",
            comment_heavy.len(),
            tolerant - read_buf
        );
    }
}
