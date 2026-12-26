# 五层调度与内存保底教程：外层 async 收派 × 类盆执行 × 池句柄 × 分层字节预算

> 读者：已跑完 [三十分钟教程](thirty-min.md) 或 README 快起，想要「多类别任务 +
> 优先级 + 池化内存保底」组合能力的你。
> 五层统一模型 = **外层 async 收派 + 任务调度 + 线程调度 + 池调度 + 内存预算**，
> 在本仓库对应三个 opt-in 模块（`tiered_basin`、`tiered_basin::async_bridge`、
> `ObjectPool` + `TieredByteBudget`）。本教程每步只加一层、逐级叠加；
> 全部代码块取自可运行示例 [`skeleton-infra/examples/five_layer_basin.rs`](../../skeleton-infra/examples/five_layer_basin.rs)，
> 预期输出均为该示例真实运行捕获文本（`basin_switches` 一项每次运行不同）。
> 个别代码块是示例的忠实节录或教学简化示意（已随文标注），照抄即可复现输出。

## 第 0 步（选读）：读者与选型表——什么场景该用哪一层

**先选型再动手**。五层是组合件，不是每层都该开的默认项：

| 你的负载 | 正确选择 | 不要用 | 为什么 |
|---|---|---|---|
| **单类别极短微任务拼极限 QPS**（K=1 微任务） | 默认 FIFO `ThreadPool` | ❌ 类盆执行器 | **不适用 K=1：产品层已正式撤回早期『K=1 直通 `<1.03`』吞吐承诺**（修订历史见 gh-344/gh-351）。Gate 0 历史复现实测：K=1 微任务吞吐约为纯 FIFO 的 **7%–25%**（本轮内核锁合并优化后提升约 1.4×，但仍远低于裸 FIFO；该数据为 Gate 0 历史复现，复验后数据见 #344 更新）。原因：原子批次装箱与任务槽元数据开销 |
| 纯 IO / 定时器 / 网络编解码（无 CPU 批） | Tokio + `FxScope` 直接托管 | ❌ 内层阻塞执行器 | 内层是 OS 线程阻塞批执行，给纯 async 负载加一层无收益的线程搬运 |
| 单池独占、无多方配额竞争 | `ObjectPool::new` / `with_byte_quota` | ❌ 分层预算 | 三账本（保底/弹性/全局）为多参与者隔离而生，单参与者是纯开销 |
| **多类别混合并发**（如图像类 + 音频类） | ✅ 类盆执行器（K=类别数） | — | 类别盆粘滞消费带来局部性收益 |
| **有重量档优先级与公平兜底诉求** | ✅ `weight_tier` + `fairness_dispatch_cap` | — | 服务机会界（非墙钟界）兜底全局最老任务 |
| **需要池内存配额隔离**（A 类爆量不得饿死 B 类） | ✅ `TieredByteBudget` 保底 | — | 结构性保证：他人抢满弹性后你的保底仍在 |

**内存预算语义（小内存机器选型必知）**：预算只统计池内 **idle 驻留字节**——已借出的
对象**不占**预算额度（由池自身 `max` 宇宙配额上界约束）。所以「reserve=512B」**不是**
「最多借出 512B 的对象」，而是「闲置时最多给你留 512B 的缓冲」。

**外层 async × 内层阻塞分工铁律**：IO/定时器/超时放外层（Tokio），CPU 或阻塞计算批
放内层（执行器 worker）；**绝不在内层闭包里再反向同步阻塞等外层**（会占死 worker，
外层 timer 也救不了它）。

**跨语言边界铁律**：若从这五层拿到结果要交给 C/TS/Python/Go/Java 等任何外部宿主
语言，必须**拷贝成对方原生拥有类型移交**（如字节数组/字节串），Rust 侧立即释放本地
内存；不要把 Rust 内部缓冲的裸指针/借用长期借给外部宿主（GC 生命周期不同步易
use-after-free，跨分配器释放易毁堆）。

## 第 1 步（2 分钟）：建项目、接依赖

框架未发布 crates.io，教程期用路径依赖。**在 udf-frame 仓库外**任选目录建项目。
**禁在 `udf-frame/` 树内 `cargo new`**——新包会被根 workspace 吸收，照做即仓库损坏
（`multiple workspace roots`）：

```sh
mkdir -p ~/five-layer-demo && cd ~/five-layer-demo
cargo new five-layer && cd five-layer
```

`Cargo.toml` 整体替换为（`<UDF_ROOT>` 换成你的 udf-frame 克隆绝对路径）：

```toml
[package]
name = "five-layer"
version = "0.1.0"
edition = "2021"

# 独立 workspace 装甲行：防被上层 workspace 吸收
[workspace]

[dependencies]
udf-skeleton-infra = { path = "<UDF_ROOT>/skeleton-infra", features = [
    "class-basin",
    "tokio",
] }
tokio = { version = "1", features = ["rt-multi-thread", "macros", "time", "sync"] }
```

**feature 表（谁能用哪些层）**：

| feature | 解锁的层 | 说明 |
|---|---|---|
| `pool`（**默认已含**） | 第 5 层：`ObjectPool` + `ByteBudget` + `TieredByteBudget` | 纯 std，连带 `memgov` |
| `class-basin` | 第 2/3/4 层：`tiered_basin`（执行器 + 池句柄包装） | 连带 `pool`；纯 std |
| `class-basin,tokio` | 第 1 层：`tiered_basin::async_bridge`（外层 async 收派） | `tokio` 单开不解锁桥接 |
| 五层栈一步到位 | `features = ["class-basin", "tokio"]` | 五层全开（`class-basin` 已连带 `pool`） |
| ⚠️ 别拿 `full` 当五层开关 | `features = ["full"]` | `full` 是部分传统开关的并集，**不含** `class-basin`——五层栈照上一行 |

在仓库内直接体验完整串联（不用建项目）：

```sh
cargo run -p udf-skeleton-infra --example five_layer_basin --features class-basin,tokio,pool --release
```

## 第 2 步：第 5 层——内存保底池 + 池借还

只开 `pool` feature 就能用。`TieredByteBudget::new(total, &[TierSpec…])` 建三账本
预算器：每个参与者有构造期定死、**不可被他人占用**的 `reserved_bytes` 保底；
超出自身剩余保底的归还认领在 `elastic_enabled` 时竞争共享弹性区。

```rust
use std::sync::Arc;
use skeleton_infra::objpool::ObjectPool;
use skeleton_infra::tiered_budget::{TierSpec, TieredByteBudget};

// 16 KiB 总预算：A/B 各保底 6 KiB，共享弹性 4 KiB。
let budget = TieredByteBudget::new(
    16 * 1024,
    &[
        TierSpec { reserved_bytes: 6 * 1024, elastic_enabled: true },
        TierSpec { reserved_bytes: 6 * 1024, elastic_enabled: true },
    ],
);
// 两池共享同一份预算，各自绑定参与者槽（0 / 1）。
let pool_a = ObjectPool::with_tiered_byte_quota(
    8, 4, Vec::<u8>::new, Arc::clone(&budget), 0, |v: &Vec<u8>| v.capacity(),
);
let pool_b = ObjectPool::with_shared_tiered_byte_quota(
    8, 4, Vec::<u8>::new, Arc::clone(&budget), 1, |v: &Vec<u8>| v.capacity(),
);
```

`weight` 钩子按**对象真实驻留字节**计量（`Vec` 用 `capacity()`，不是 `size_of`），
归还入池时按它认领。借出/归还对 `held` 的影响（示例阶段 0 实测捕获）：

```text
借出并写入 1024B …… budget.held=0（已借出对象不占预算！）
归还入池 …… budget.held=1024（归还 idle 驻留才认领 1024B）
再次借出（复用同一件）…… budget.held=0
再次归还 …… budget.held=1024
演示池析构 → budget.held=0（池析构回卷全部 idle 认领）
```

**这步教你什么**：预算是「闲置留存配额」，不是并发上限——借出瞬间 `held` 归零；
池析构回卷全部认领，三账本清零无泄漏。

## 第 3 步：第 2/3 层——执行器的任务/线程/类盆调度（同步面）

加 `class-basin` feature。`ExecutorBuilder` 构造期三个必填项（不设 `build` 报
`ConfigError`）：`sticky_mode`、`fairness_dispatch_cap`（要 `None` 也须显式传）、
`close_pool_policy`。

```rust
use std::time::Duration;
use skeleton_infra::tiered_basin::{
    CancelToken, ClosePoolPolicy, ExecutorBuilder, StickyMode, SubmitItem, SubmitOptions,
    TaskExit,
};

let exec = ExecutorBuilder::with_shape(4, 3) // 4 类别桶 × 3 重量档（不是 4 线程！）
    .sticky_mode(StickyMode::BoundedStickyImmersion {
        max_batch_q: 4,
        max_slice_t: Duration::from_millis(2),
    })
    .fairness_dispatch_cap(Some(64))
    .close_pool_policy(ClosePoolPolicy::RetainIdle)
    .worker_count(4) // OS 线程数在这里
    .build()
    .expect("config valid");

// 同步提交：handle 随闭包进入 worker，任务返回时按需归还。
let cid = exec.class_id(0).expect("slot < k");
let item = SubmitItem {
    options: SubmitOptions { weight_tier: 0, class_id: cid, cancellable: true },
    handle: (),
    job: move |_: CancelToken, _: ()| TaskExit::Completed(10u64),
};
let outcome = exec.submit(item).expect("executor open").wait();
```

示例阶段 1 同步提交 4 个任务并 `wait`（实测捕获）：

```text
同步 submit 4 个任务并 wait：结果 = [0, 10, 20, 30]
metrics: completed=4 pending=0 running=0 workers_alive=4
```

**这步教你什么**：`k` 是类别桶数、`w` 是重量档层数，`worker_count` 才是 OS 线程数；
任务闭包签名是 `FnOnce(CancelToken, H) -> TaskExit<R>`——第二个参数 `H` 就是
`SubmitItem.handle`（第 4 步用它传池句柄）。

### Min-Active 轻重保底（opt-in）

重量档 + 粘滞能保证「高档优先、老任务有服务机会界」，但压不住一种饿死：某组任务
持续被其它组的洪峰抢走全部 worker，该组「队列非空却在途为 0」长达整个洪峰。
`min_active_floor(vec![...])`（默认关闭）专治这个：传入长度等于 `k` 的类→组映射
（组号 `0..8`），只要某组队列里有未认领任务且该组在途 worker 数为 0，下一个认领
的 worker 就优先帮该组干至少 1 个任务——保证每个被保底的组至少有 1 个执行资源
在服务它；判据对任何组双向对称（轻活洪峰同样保不住会饿死的重活组）。保底不触发
时 worker 照常按粘滞/重量层认领（work-conserving 不空睡），也绝不打断正在跑的
任务；关闭时热路径行为与不配完全一致。

```rust
use std::time::Duration;
use skeleton_infra::tiered_basin::{ClosePoolPolicy, ExecutorBuilder, StickyMode};

// k=4 类：类 0、1 归「轻」组 0，类 2、3 归「重」组 1（组号 0..8，上限 8 组）。
let exec = ExecutorBuilder::with_shape(4, 3)
    .sticky_mode(StickyMode::BoundedStickyImmersion {
        max_batch_q: 64,
        max_slice_t: Duration::from_millis(2),
    })
    .fairness_dispatch_cap(None) // 关掉全局最老抽样，保底独立生效
    .min_active_floor(vec![0, 0, 1, 1]) // 长度必须 == k，否则 InvalidClassCount
    .close_pool_policy(ClosePoolPolicy::RetainIdle)
    .worker_count(4)
    .build()
    .expect("config valid");

// 只读观察：未开启返回 None；开启后看保底真实触发次数与各组在途快照。
let stats = exec.min_active_floor_stats().expect("floor enabled");
assert_eq!(stats.active_by_group, vec![0, 0]);
```

示例 [`five_layer_basin.rs`](../../skeleton-infra/examples/five_layer_basin.rs) 的
「阶段 6」用双 `Barrier` 确定性演示了这段：先让重活组占满全部 4 个 worker、再排入
12 个轻活任务，放行后保底必触发（断言 `floor_claims > 0`），输出见下方真实运行捕获。

选型纪律：推荐「保底非空组数 `<= worker_count`」（组数可超配 worker 数，多组同时
挨饿时按组内最老入队公平轮流，不会永久饿死，只是响应变慢）。诚实说明：legacy
`DynamicTierPlugin` 自动升降档已 `#[deprecated]` 保留作负例对照，实测不适用于双向
互助或防饥饿保底——轻重互助用本节 `min_active_floor`，全局最老兜底用
`fairness_dispatch_cap`，两者正交可同开（保底触发也按普通 dispatch 递增公平计数，
`M` 服务机会界不受影响）。

## 第 4 步：第 4 层——池句柄（`wrap_owned` 绑定 close 策略）

`pool.acquire_owned()` 借出 `'static` 句柄（`Owned<T>`），再用
`exec.wrap_owned(owned)` 包成绑定执行器 `ClosePoolPolicy` 的 `PooledHandle<T>`：
执行器 close 之后延迟释放的句柄按策略回池（`RetainIdle`）或销毁（`DropOnReturn`）。

任务体真实工作在示例里收敛为 `fill_and_sum`（把缓冲写成 `BUF_BYTES = 1024` 的
1KiB 图样——字节值 = `seed % 251`——再求和）；`id = 0` 时字节全 0（sum=0），
`id = 1` 时字节全 1（sum=1024），正好对应下方输出：

```rust
const BUF_BYTES: usize = 1024;

/// 任务体真实工作：把缓冲写成 1KiB 图样（字节值 = `seed % 251`）并求和。
fn fill_and_sum(buf: &mut Vec<u8>, seed: u64) -> u64 {
    buf.clear();
    buf.resize(BUF_BYTES, (seed % 251) as u8);
    buf.iter().map(|&b| b as u64).sum()
}

for id in 0..2u64 {
    let pool = if id.is_multiple_of(2) { &pool_a } else { &pool_b };
    let cid = exec.class_id(id as u32).expect("slot < k");
    let owned = pool.acquire_owned();    // 第 5 层借出（'static）
    let handle = exec.wrap_owned(owned); // 第 4 层包装（绑定 close 策略）
    let item = SubmitItem {
        options: SubmitOptions {
            weight_tier: (id % 3) as u8,
            class_id: cid,
            cancellable: true,
        },
        handle,                          // H = PooledHandle<Vec<u8>>
        job: move |token: CancelToken, mut buf: PooledHandle<Vec<u8>>| {
            if token.is_cancelled() {
                return TaskExit::Cancelled; // 协作取消：闭包自查取消标志
            }
            TaskExit::Completed(fill_and_sum(&mut buf, id))
        },
    };
    match exec.submit(item).expect("executor open").wait() {
        WaitOutcome::Completed(sum) => println!("task{id}: sum={sum}（缓冲写满并求和）"),
        other => panic!("stage 2 honest completion expected, got {other:?}"),
    }
}
```

示例阶段 2 两个任务各带一件池缓冲（tag 0 → 池 A、tag 1 → 池 B，实测捕获）：

```text
task0: sum=0（缓冲写满并求和）
task1: sum=1024（缓冲写满并求和）
budget.held=2048（A/B 各 1 件缓冲 idle 驻留认领 1024B）
池构造数 A=1 B=1（首次各造一件，宇宙配额 max=16 内）
```

**这步教你什么**：闭包结束时 `buf` 析构 → 自动回池并按 `capacity()` 认领预算——
句柄生命周期由类型系统托管，调用方不手动还池。

## 第 5 步：第 1 层——外层 async 桥接（提交/超时/取消）

再加 `tokio` feature，`AsyncBasinClient` 把执行器包成可克隆的 async 提交口。
**桥接分工**：提交与等待在 Tokio 侧（`run_async` 一线两步）；内层 worker 仍同步
阻塞执行闭包——IO/定时器在外层，CPU 批在内层。`Executor::join` 是同步面 API
（join OS 线程），**绝不在 async 上下文调用**——挪到自有线程。

```rust
use std::time::Duration;
use skeleton_infra::tiered_basin::async_bridge::{AsyncBasinClient, BasinAsyncResult};

let client = AsyncBasinClient::new(exec); // Clone 仅增引用计数

// 提交 + 有界等待一步到位；快任务在前几轮 yield_now 重查即返回（无毫秒 sleep 税）。
match client.run_async(item, Some(Duration::from_secs(5))).await.expect("executor open") {
    BasinAsyncResult::Completed(v) => { /* 恰好一次交付 */ }
    BasinAsyncResult::Inner(outcome) => { /* 内层五态终态透传（取消/panic/worker 退出） */ }
    BasinAsyncResult::TimedOut { task } => {
        // 外层到期：已 best-effort request_cancel；句柄保留可继续观察。
        // 注意：外层超时不是内层强杀——闭包不查取消标志就诚实完成。
    }
}
```

示例阶段 3 的超时演示（外层 20ms 截止、内层睡 ~150ms 不查标志，实测捕获）：

```text
外层 with_timeout(20ms) → TimedOut（已 best-effort 请求协作取消）
稍后 outcome()=Some(Completed)——外层超时不是内层强杀，任务诚实完成
into_inner().wait_timeout → 结果取回 = ()
```

`BasinTask::into_inner()` 是同步侧逃生口：外层超时后想拿回迟到结果，取回内层
`TaskHandle` 做同步 `wait` / `wait_timeout`。

## 第 6 步：五层合并——完整串联与收敛指标解读

跑完整示例（阶段 4 把前四层全串起来：8 波 × 8 任务，覆盖全部 4 tag × 3 档）：

```sh
cargo run -p udf-skeleton-infra --example five_layer_basin --features class-basin,tokio,pool --release
```

完整真实 stdout（`basin_switches` 每次运行不同，其余为确定性读数）：

```text
=== 阶段 0：第 5 层——分层字节预算 + 对象池（内存保底） ===
建预算 total=16384 reserve(A)=6144 reserve(B)=6144 共享弹性=4096
借出并写入 1024B …… budget.held=0（已借出对象不占预算！）
归还入池 …… budget.held=1024（归还 idle 驻留才认领 1024B）
再次借出（复用同一件）…… budget.held=0
再次归还 …… budget.held=1024
演示池析构 → budget.held=0（池析构回卷全部 idle 认领）
=== 阶段 1：第 2/3 层——任务调度 + 线程调度（同步面） ===
ExecutorBuilder::with_shape(4, 3)：4 类别桶 × 3 重量档 × worker_count(4) OS 线程（w 不是线程数！）
同步 submit 4 个任务并 wait：结果 = [0, 10, 20, 30]
metrics: completed=4 pending=0 running=0 workers_alive=4
=== 阶段 2：第 4 层——池句柄（wrap_owned 绑定 close 策略） ===
task0: sum=0（缓冲写满并求和）
task1: sum=1024（缓冲写满并求和）
budget.held=2048（A/B 各 1 件缓冲 idle 驻留认领 1024B）
池构造数 A=1 B=1（首次各造一件，宇宙配额 max=16 内）
=== 阶段 3：第 1 层——外层 async 桥接（AsyncBasinClient） ===
2 个池任务经 run_async 并发收派 → sum = [4096, 5120]
外层 with_timeout(20ms) → TimedOut（已 best-effort 请求协作取消）
稍后 outcome()=Some(Completed)——外层超时不是内层强杀，任务诚实完成
into_inner().wait_timeout → 结果取回 = ()
budget.held=2048（A/B 各 1 件缓冲 idle 驻留）
=== 阶段 4：五层全链路——64 任务流水线（8 波 × 8，覆盖 4 tag × 3 档） ===
wave 0/8 …… 完成 8，budget.held=8192
wave 1/8 …… 完成 16，budget.held=8192
wave 2/8 …… 完成 24，budget.held=8192
wave 3/8 …… 完成 32，budget.held=8192
wave 4/8 …… 完成 40，budget.held=8192
wave 5/8 …… 完成 48，budget.held=8192
wave 6/8 …… 完成 56，budget.held=8192
wave 7/8 …… 完成 64，budget.held=8192
per-tag 完成: tag0=16 tag1=16 tag2=16 tag3=16
执行器指标: pending=0 running=0 completed=73 basin_switches=68（跨盆切换每次运行不同）
结果守恒: 64/64 唯一且正确
预算峰值(波界采样) held=8192
=== 收官：优雅关闭 + 守恒断言 ===
close_drain + join: workers_joined=4 completed_total=73 其他终态=取消0+0 panic=0 worker_exit=0 超时后完成=0
池回收 A: 构造=4 复用=30 降级=0 借出=0 idle=4
池回收 B: 构造=4 复用=30 降级=0 借出=0 idle=4
预算终态: held=8192（idle 驻留） reserve(A)=4096 reserve(B)=4096 elastic=0
=== 阶段 6：Min-Active 轻重保底（opt-in）× 池句柄联动 ===
min_active_floor: 保底触发=true 收尾后各组在途=[0, 0]
全部断言通过：任务守恒 ✔ 结果唯一 ✔ 池归还 ✔ 预算清零 ✔
```

**收敛指标解读**（健康运行的画像，偏离任何一条都要查）：

- **completed_total=73** = 全部接受任务（4+2+3+64），取消/panic/worker 退出/超时后
  完成全 0——句柄与任务精确守恒，`result_unobserved=0` 表示每个结果恰好取回一次。
  口径说明：「超时后完成」（`completed_after_timeout`）只统计**内层**
  `TaskHandle::wait_timeout` 触发过超时的任务；桥接层 `AsyncBasinClient` 的外层
  `with_timeout` 只 best-effort 置 `CancelToken`、不置内层 `timed_out` /
  `wait_deadline`，因此阶段 3 外层超时后迟到的任务**不计入**该计数——收官为 0
  是符合设计的，不是漏统计。
- **构造=4 / 复用=30 / 降级=0**：每池稳定 4 件对象循环复用（波界全借出归还），
  `降级=0` 说明从未击穿宇宙配额；`借出=0` + `idle=4` = 全部归还且留存。
- **held 峰值=终态=8192**（= 8 件 × 1024B idle 驻留），保底内认领（4096+4096 ≤
  6144+6144），弹性区没动；池析构后 `held=0` 三账本清零。
- **basin_switches**：跨盆切换次数与调度时序相关（每次运行不同），只用于观察
  `StickyMode` 的粘滞/兜底行为，不是守恒量。
- `workers_joined=4`：join 是同步面收口（示例放在自有线程），报告时全部 worker
  已退出、每任务终态恰好写一次。

## 参数速查表

| 参数 | 含义与约束 |
|---|---|
| `new(k, w)` / `with_shape(k_tags, weight_tiers)` | `k` = tag 类别桶数（1..=64）；`w` = 重量/高度档位层数（1..=8）——**不是 worker 数**；两形等价，别名自解释 |
| `worker_count(n)` | OS worker 线程数（1..=1024，默认 4），与 `k`/`w` 完全独立 |
| `StickyMode::StickyFIFO` | 当前盆未空只从当前盆取（保留同盆局部性）；配 `fairness_dispatch_cap` 开最老任务机会兜底 |
| `StickyMode::BoundedStickyImmersion { max_batch_q, max_slice_t }` | 最多连续消费当前盆 `max_batch_q` 个或 `max_slice_t` 时间片后重选全局最高非空档（防高档饿死；legacy `DynamicTierPlugin` 自动升降档已废弃保留作负例对照，实测不适用于双向互助或防饥饿保底——那两类诉求用 `min_active_floor` / 本行配 `fairness_dispatch_cap`） |
| `fairness_dispatch_cap(Some(M))` | 全局最老 Ready 任务在 claim 前经历的非自身 dispatch 次数上界 `≤ M`；**服务机会界，不是墙钟界**；`Some(0)` 非法，`None` 也要显式传 |
| `min_active_floor(Vec<u8>)` | Min-Active 轻重保底（opt-in，默认关闭）：某组队列非空且在途为 0 ⇒ 下一个认领优先服务该组至少 1 个任务；组号 `0..8`，长度必须 `== k`（否则 `InvalidClassCount`）；`min_active_floor_stats()` 观察触发计数与各组在途 |
| `TierSpec { reserved_bytes, elastic_enabled }` | 静态保底（闲时不外借，他人不可占用）+ 是否参与弹性竞争；纪律 `Σreserved ≤ total`（超出构造期 panic），建议 ≤ 50% total。**多 participant 实测边界**（2026-12-26 四臂隔离，16 干净轮）：单 participant 25% reserve 在争抢下命中率/吞吐有小幅净收益；**多 participant + 高频借还翻滚（churn）负载下 reserve 反而压低该类命中率与尾延迟**（借走-归还波把驻留槽挤进 reserve 又被翻滚稀释）——重翻滚画像请用「多 participant 记账 + reserve 全 0」（隔离归因仍有 ~9% 吞吐与 ~11% 丢弃改善），reserve 保底留给单 participant 或低翻滚画像，实测数字见 `reports/2026-12-26-pathb-isolation-verdict.md` |
| `ObjectPool::new(max, idle_cap, …)` | `max` = 宇宙上界（idle + 正常借出，降级直构除外）；`idle_cap` = 闲置留存件数——`idle_cap ≤ max`，归还超 idle_cap 即丢弃计数 |
| 桥接 `BasinAsyncResult::TimedOut { task }` | 外层截止已到且已 best-effort 请求取消；**任务未停**，`task` 可继续 `outcome()` 观察或 `into_inner()` 同步等待 |
| 桥接 `BasinAsyncResult::Inner(o)` | 内层真实终态透传（`CancelledBeforeStart`/`CancelledCooperative`/`Panicked`/`WorkerExit`），与外层超时无关 |
| `into_inner()` | 取回内层同步 `TaskHandle`（`wait`/`wait_timeout` 逃生口） |

## 常见坑「故意踩坑」

1. **把 `w` 当 worker 数**。`with_shape(2, 64)` 想要 64 线程 → `build()` 返回
   `ConfigError::InvalidWeightTierCount`（`w` 上限 8）；`with_shape(2, 2)` 恰好撞上
   默认 worker 数 4 时看起来「正常」，实际 OS 线程数由 `worker_count` 单独决定——
   修正姿势：线程数永远只调 `worker_count`，`w` 只管优先级层数。
2. **把内存保底当并发借出上限**。`reserve=512B` 以为「最多借 512B 的对象」→ 实际
   `acquire`/`acquire_owned` **永不阻塞、永不失败**：宇宙有位就正常借、宇宙满了还会
   降级直构（`metrics().degraded` 留痕）。保底只约束「归还入池时的闲置留存认领」；
   已借出对象不占预算。真要限并发，用外层信号量/准入闸，不是预算。
3. **`TimedOut` 后以为内层已强杀**。外层超时只做 best-effort `request_cancel`（置
   协作标志）；闭包**不检查标志就照常跑完**（示例阶段 3 实测：20ms 截止后任务
   ~150ms 诚实完成，`outcome()=Completed`）。想要「超时即停」必须让闭包自己周期性
   查 `CancelToken::is_cancelled()` 并返回 `TaskExit::Cancelled`——协作式，绝不强杀
   OS 线程。
4. **默认 feature 找不到 `tiered_basin` 模块**。不加 `class-basin` 直接
   `use skeleton_infra::tiered_basin::…` → 编译期 `unresolved import`（该模块
   feature 门控，未开启时零编译零导出）。桥接同理：只开 `tokio` 不开
   `class-basin` 也没有 `async_bridge`。修正姿势：feature 加 `class-basin`
   （example/test 目标记得在 Cargo.toml 配 `required-features`，否则 hollow gate）。
5. **忘配三必填项**。`sticky_mode` / `fairness_dispatch_cap` / `close_pool_policy`
   任意缺一个，`build()` 返回对应 `ConfigError`（`StickyModeRequired` /
   `FairnessCapRequired` / `ClosePolicyRequired`）——无隐藏默认值是刻意的：这三项
   都是行为语义选择，框架不替你拍板。
6. **拿五层结果直接喂外部宿主语言**。把 `PooledHandle<Vec<u8>>`/`R` 的裸指针/借用
   交给 C/TS/Python/Go/Java 长期持有 → 宿主 GC 与 Rust 所有权生命周期不同步，
   use-after-free 或跨分配器释放毁堆。修正姿势：拷贝成宿主原生拥有类型（字节
   数组/字节串）移交，Rust 侧立即释放本地内存；大块热点数据确需零拷贝时，用
   「持有 Arc 所有权的 opaque 句柄 + 配套析构回调」成对暴露。
