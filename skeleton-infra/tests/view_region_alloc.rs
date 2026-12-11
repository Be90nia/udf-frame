#![cfg(all(feature = "view", feature = "memgov"))]
//! 大载荷分配面（issue#247 / D-247-2）：同一 `TAG_BYTES` 载荷，默认值面 vs
//! `read_snapshot_raw` 旁路的 allocs/op 与 peak_bytes 对照（验收闸：旁路必须
//! **不高于**默认路径）。
//!
//! 独立测试二进制（独立进程 = 独立分配器计数）：cargo test 按二进制并行进程，
//! 本文件的分配读数不被其它测试文件的并发分配污染；文件内两测试仍共享进程
//! 分配器，故以 [`ALLOC_GUARD`] 串行计量段。

use std::sync::Mutex;

use serde_json::Value;
use skeleton::view::region_layout::{ENTRY_LEN, HEADER_LEN, TLV_HEADER_LEN};
use skeleton_infra::memgov::CountingAllocator;
use skeleton_infra::view::read::{RawValue, RegionReader};

#[path = "../src/test_support/view_region_fixture.rs"]
mod view_region_fixture;

use view_region_fixture::{DECLS_KIND1, region_bytes_fixture};

#[global_allocator]
static COUNTING: CountingAllocator = CountingAllocator;

/// 文件内计量串行闸（同进程两测试共享全局分配器计数）。
static ALLOC_GUARD: Mutex<()> = Mutex::new(());

/// 静态探针：分配器必须真的在计数（形态照 benches/infra.rs 的仪表闸）。
fn assert_allocator_instrumented() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static PROBE: AtomicUsize = AtomicUsize::new(0);
    let before = CountingAllocator::total_allocs();
    let v = vec![0u8; 4096];
    PROBE.store(v.len(), Ordering::Relaxed);
    assert!(
        CountingAllocator::total_allocs() > before,
        "CountingAllocator 未装配为本测试二进制的全局分配器：分配读数恒 0"
    );
}

/// 默认值面：TAG_BYTES 逐字节 `Value` 物化（峰值随载荷线性放大）。
#[test]
fn bytes_payload_value_sink_alloc_profile() {
    let _guard = ALLOC_GUARD.lock().expect("alloc guard");
    assert_allocator_instrumented();
    for size in [64 * 1024usize, 1024 * 1024] {
        let bytes = region_bytes_fixture(size);
        CountingAllocator::reset_peak();
        let before = CountingAllocator::total_allocs();
        let r = RegionReader::read_snapshot(&bytes, &DECLS_KIND1).expect("valid region");
        let allocs = CountingAllocator::total_allocs() - before;
        let peak = CountingAllocator::peak_bytes();
        assert_eq!(r.values.len(), 1);
        assert_eq!(r.values[0].1.as_array().expect("byte array").len(), size);
        println!(
            "value sink {size}B: allocs/op={allocs} peak={peak}B (x{} payload)",
            peak / size
        );
        // 逐字节物化：峰值至少 payload × size_of::<Value>()（每字节一个 Value）。
        assert!(
            peak >= size * std::mem::size_of::<Value>(),
            "value sink peak {peak}B < payload×size_of::<Value>() — schema changed?"
        );
        assert!(allocs >= 1);
    }
}

/// 旁路值面：零拷贝借用，allocs/op 与峰值必须**不高于**默认路径（验收闸）。
#[test]
fn bytes_payload_raw_sink_alloc_not_worse() {
    let _guard = ALLOC_GUARD.lock().expect("alloc guard");
    assert_allocator_instrumented();
    for size in [64 * 1024usize, 1024 * 1024] {
        let bytes = region_bytes_fixture(size);

        CountingAllocator::reset_peak();
        let b0 = CountingAllocator::total_allocs();
        let rv = RegionReader::read_snapshot(&bytes, &DECLS_KIND1).expect("valid region");
        let value_allocs = CountingAllocator::total_allocs() - b0;
        let value_peak = CountingAllocator::peak_bytes();
        drop(rv); // 值面树先释放再计量旁路：peak 是 live 峰值口径，带着 2 MiB 活树会把旁路峰值垫高

        CountingAllocator::reset_peak();
        let b1 = CountingAllocator::total_allocs();
        let rr = RegionReader::read_snapshot_raw(&bytes, &DECLS_KIND1).expect("valid region");
        let raw_allocs = CountingAllocator::total_allocs() - b1;
        let raw_peak = CountingAllocator::peak_bytes();

        // 载荷在区域内的绝对位置：header(32)+index(24)+TLV 头(5)。
        let payload_at = HEADER_LEN + ENTRY_LEN + TLV_HEADER_LEN;
        assert_eq!(
            rr.values[0].1,
            RawValue::Bytes(&bytes[payload_at..payload_at + size])
        );
        println!(
            "{size}B payload: value allocs/op={value_allocs} peak={value_peak}B | raw allocs/op={raw_allocs} peak={raw_peak}B"
        );
        assert!(
            raw_allocs <= value_allocs,
            "raw sink allocs {raw_allocs} > value sink {value_allocs}"
        );
        assert!(
            raw_peak * 8 < value_peak,
            "raw peak {raw_peak}B not clearly below value peak {value_peak}B"
        );
    }
}
