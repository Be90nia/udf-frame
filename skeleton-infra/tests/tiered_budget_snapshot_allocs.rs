//! T-05 零分配面专用测试二进制（FP-1/3A，V4.0 §2.4；`harness = false` 独占进程）。
//!
//! 为什么单独成目标：lib 测试二进制按 memgov 不变量**禁装** CountingAllocator
//! 全局分配器（`leak_guard_degrades_to_noop_without_counting_allocator` 钉死）；
//! 共享测试二进制内其余并行测试的分配会污染计数器（实测 255→256 假红）。
//! 本目标 `harness = false` 单线程独占进程，读数窗口内无任何并发分配源。
//!
//! 口径同 `benches/infra.rs`：CountingAllocator 必须是本二进制的全局分配器，
//! 否则计数恒 0、断言失真（入口先自检）。

// 本二进制全局分配器 = CountingAllocator（计量前提，口径同 benches/infra.rs）。
// 本目标 required-features = ["pool"]（memgov 随 pool 可用），仅随 pool 面构建。
#[global_allocator]
static PR_A_ALLOC: skeleton_infra::memgov::CountingAllocator =
    skeleton_infra::memgov::CountingAllocator;

fn main() {
    #[cfg(feature = "pool")]
    {
        use skeleton_infra::memgov::CountingAllocator;
        use skeleton_infra::tiered_budget::{TierSpec, TieredByteBudget};

        // 计量前提自检：分配器确已装配（否则读数恒 0 断言失真）
        let probe = CountingAllocator::total_allocs();
        let _probe_vec: Vec<u8> = Vec::with_capacity(64);
        assert!(
            CountingAllocator::total_allocs() > probe,
            "CountingAllocator 未装配为全局分配器：零分配断言失真"
        );

        let budget = TieredByteBudget::new(
            100,
            &[
                TierSpec {
                    reserved_bytes: 20,
                    elastic_enabled: true,
                },
                TierSpec {
                    reserved_bytes: 30,
                    elastic_enabled: false,
                },
            ],
        );
        let _ = budget.try_take_for(0, 15);
        let _ = budget.try_take_for(0, 10);
        let _ = budget.approximate_snapshot_for(0); // 预热路径
        let before = CountingAllocator::total_allocs();
        let _ = budget.approximate_snapshot_for(0);
        let _ = budget.approximate_snapshot_for(1);
        let after = CountingAllocator::total_allocs();
        assert_eq!(
            after, before,
            "快照调用必须零堆分配（3 次既有原子读数，无堆路径、0 新计数 0 新原子写）"
        );
        println!("T-05 alloc-free: OK (before={before} after={after})");
    }
    #[cfg(not(feature = "pool"))]
    {
        println!("pool feature off: T-05 alloc-free skipped");
    }
}
