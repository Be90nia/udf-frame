#![cfg(feature = "pool")]
//! Path B 窄切片池级测试：单 shard 粒度、共享物理 `ObjectPool` × 多逻辑
//! participant 的 reserve 隔离（设计稿 v3 §4 池级清单 ①-⑧）。
//!
//! 前提（§3.3 保护边界）：`idle_cap×件重 > 字节预算` 由各测预算参数保证
//! （字节账先绑，否则「保护」测出零伪影）。全部确定性单线程驱动；tiered
//! 账本为原子计数，静息态读数精确。
//!
//! 账本层 4 条已在 `verify/2026-12-26-pathb-poc/tests/pathb_ledger.rs` 绿；
//! 本文件只测池级路径（acquire_for/insert_for/归还重认领/prune/resize/Drop）。

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use skeleton::clock::MockClock;
use skeleton_infra::objpool::{ObjectPool, ObjectPoolTuning};
use skeleton_infra::tiered_budget::{TierSpec, TieredByteBudget};

const A: usize = 0;
const B: usize = 1;

fn spec(reserved: usize) -> TierSpec {
    TierSpec {
        reserved_bytes: reserved,
        elastic_enabled: true,
    }
}

/// Drop 计数对账哨兵：`live` 构造 +1 / 析构 -1（终值 0 = 零泄漏），
/// `drops` 累计析构次数（重复释放会使 live 下溢回绕成巨值，同被终值断言抓出）。
#[derive(Debug)]
struct Tracked {
    cap: usize,
    live: Arc<AtomicUsize>,
    drops: Arc<AtomicUsize>,
}

impl Tracked {
    fn new(cap: usize, live: &Arc<AtomicUsize>, drops: &Arc<AtomicUsize>) -> Self {
        live.fetch_add(1, Ordering::SeqCst);
        Tracked {
            cap,
            live: Arc::clone(live),
            drops: Arc::clone(drops),
        }
    }

    fn factory(
        live: Arc<AtomicUsize>,
        drops: Arc<AtomicUsize>,
        cap: usize,
    ) -> impl Fn() -> Tracked + Send + Sync + 'static {
        move || Tracked::new(cap, &live, &drops)
    }
}

impl Drop for Tracked {
    fn drop(&mut self) {
        self.live.fetch_sub(1, Ordering::SeqCst);
        self.drops.fetch_add(1, Ordering::SeqCst);
    }
}

/// 仅服务 `assert_eq!(insert 结果, None)` 形态的相等判定（按件重代理）；
/// 本文件不用它做对象间身份比较（身份走 `cap` 直读）。
impl PartialEq for Tracked {
    fn eq(&self, other: &Self) -> bool {
        self.cap == other.cap
    }
}

/// 每测独立的析构对账固定装置。
struct Fixture {
    live: Arc<AtomicUsize>,
    drops: Arc<AtomicUsize>,
}

impl Fixture {
    fn new() -> Self {
        Fixture {
            live: Arc::new(AtomicUsize::new(0)),
            drops: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn tracked(&self, cap: usize) -> Tracked {
        Tracked::new(cap, &self.live, &self.drops)
    }

    fn factory(&self, cap: usize) -> impl Fn() -> Tracked + Send + Sync + 'static {
        Tracked::factory(Arc::clone(&self.live), Arc::clone(&self.drops), cap)
    }

    /// 静止窗口对账：live == 0（零泄漏；重复释放会使 live 回绕非零）。
    fn assert_all_dropped(&self) {
        assert_eq!(
            self.live.load(Ordering::SeqCst),
            0,
            "对象泄漏或重复释放（live != 0）"
        );
    }
}

fn weight_of(t: &Tracked) -> usize {
    t.cap
}

/// 静息态守恒对账（口径同账本层 PoC）：全局 held == Σ reserved_held +
/// elastic_held，且各账不越自身硬顶。
fn assert_conservation(budget: &TieredByteBudget) {
    let held = budget.held();
    let sum: usize = (0..budget.participant_count())
        .map(|p| budget.reserved_held(p))
        .sum::<usize>()
        + budget.elastic_held();
    assert_eq!(held, sum, "静息守恒破坏: held != Σ reserved + elastic");
    assert!(held <= budget.total(), "全局 held 越顶");
    for p in 0..budget.participant_count() {
        assert!(
            budget.reserved_held(p) <= budget.reserved_bytes(p),
            "participant {p} reserve 账越自身硬顶（被他人侵占或超发）"
        );
    }
    assert!(
        budget.elastic_held() <= budget.elastic_capacity(),
        "elastic 账越硬顶"
    );
}

/// 计数器精确对账：attempts == granted + rejected，分项闭合。
fn assert_counter_arithmetic(budget: &TieredByteBudget) {
    assert_eq!(
        budget.attempts(),
        budget.granted() + budget.rejected(),
        "attempts != granted + rejected"
    );
    assert_eq!(
        budget.granted(),
        budget.granted_reserve() + budget.granted_elastic(),
        "granted 分项不闭合"
    );
    assert_eq!(
        budget.rejected(),
        budget.rejected_global_cap() + budget.rejected_source_quota(),
        "rejected 分项不闭合"
    );
}

/// 捕获预期 panic 且不污染测试输出（静音 hook → catch_unwind → 还原 hook）。
fn catch_quiet<T>(f: impl FnOnce() -> T) -> Result<T, Box<dyn std::any::Any + Send>> {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let result = catch_unwind(AssertUnwindSafe(f));
    std::panic::set_hook(prev);
    result
}

/// 断言 catch_quiet 结果必须为 Err（不要求 Ok 侧类型实现 Debug——`Pooled`
/// 无 Debug derive，`expect_err` 编译不过；clippy `err_expect` 禁 `.err().expect`）。
fn expect_panic<T>(
    result: Result<T, Box<dyn std::any::Any + Send>>,
) -> Box<dyn std::any::Any + Send> {
    match result {
        Err(payload) => payload,
        Ok(_) => panic!("expected panic, got Ok"),
    }
}

fn panic_message(payload: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "<non-string payload>".to_string()
    }
}

/// 多 participant 池装配（账本由构造路内部创建，经 `tiered_budget()` 取观测面）。
fn multi_pool(
    fx: &Fixture,
    factory_cap: usize,
    max: usize,
    idle_cap: usize,
    total: usize,
    specs: &[TierSpec],
) -> (ObjectPool<Tracked>, Arc<TieredByteBudget>) {
    let pool = ObjectPool::with_tiered_byte_budget_multi(
        max,
        idle_cap,
        fx.factory(factory_cap),
        total,
        specs,
        weight_of,
    );
    let budget = pool
        .tiered_budget()
        .expect("multi pool must expose budget")
        .clone();
    (pool, budget)
}

// ---------------------------------------------------------------------------
// ① A 归还形成 A 的 reserve idle（insert_for 与 acquire_for→归还 两入口）
// ---------------------------------------------------------------------------

#[test]
fn t1_return_forms_reserve_idle() {
    // 预期失败形态：归还按错误 participant 重认领（默认 0 改绑 / 丢 participant
    // 字段）会让 reserved_held(A) 不涨或涨错账；acquire 未命中新建路径若提前
    // 认领，held 在借出期不为 0。
    let fx = Fixture::new();
    let (pool, budget) = multi_pool(&fx, 40, 8, 4, 100, &[spec(60), spec(40)]);
    assert_eq!(
        budget.elastic_capacity(),
        0,
        "Σreserve == total：纯 reserve 形态"
    );

    // (a) acquire 未命中（新建）：零账目动作（认领发生在归还入池时）。
    let h = pool.acquire_for(A);
    assert_eq!(h.cap, 40);
    assert_eq!(budget.held(), 0, "借出期无账可释（新建路径零认领）");
    assert_eq!(pool.metrics().constructed, 1);
    drop(h);
    assert_eq!(budget.reserved_held(A), 40, "归还按租约 participant 认领");
    assert_eq!(budget.held(), 40);
    assert_eq!(pool.metrics().core.idle, 1);

    // (b) insert_for 入口：显式 participant 认领，直落 reserve。
    assert_eq!(
        pool.insert_for(A, fx.tracked(20)),
        None,
        "20 落剩余 reserve"
    );
    assert_eq!(budget.reserved_held(A), 60);
    assert_eq!(budget.held(), 60);
    assert_eq!(pool.metrics().core.idle, 2);

    // 借出精确回卷 → 归还重认领（同一 participant 往返守恒）。
    let h = pool.acquire_for(A);
    assert_eq!(budget.reserved_held(A), 40, "借出按槽三元组精确回卷");
    assert_eq!(budget.held(), 40);
    assert_eq!(h.cap, 20, "LIFO 命中刚归还件");
    drop(h);
    assert_eq!(budget.reserved_held(A), 60);
    assert_eq!(pool.metrics().reused, 1);

    assert_conservation(&budget);
    assert_counter_arithmetic(&budget);
    drop(pool);
    assert_eq!(budget.held(), 0, "池析构回卷全部 idle 认领");
    fx.assert_all_dropped();
}

// ---------------------------------------------------------------------------
// ② B 填满 elastic 后 A 仍能 acquire_for(A) 命中自己 reserve idle
// ---------------------------------------------------------------------------

#[test]
fn t2_reserve_idle_survives_elastic_pressure() {
    // 预期失败形态：若 B 的高压能把 A 的 reserve idle 挤掉/改账（如按当前
    // acquire 者猜账、或归还把 A 的槽认领成 B 的常驻），本测在 reserved_held
    // 读数或命中对象身份处红。
    let fx = Fixture::new();
    // total=100：A reserve 40 + B reserve 20 → elastic 40。
    let (pool, budget) = multi_pool(&fx, 1, 8, 4, 100, &[spec(40), spec(20)]);

    // B 填满自身保底 + 全部弹性区。
    assert_eq!(pool.insert_for(B, fx.tracked(20)), None);
    assert_eq!(budget.reserved_held(B), 20);
    assert_eq!(pool.insert_for(B, fx.tracked(40)), None, "40 落 elastic");
    assert_eq!(budget.elastic_held(), 40);
    assert_eq!(budget.held(), 60);

    // B 的超额请求被结构性拒收（reserve+elastic 双满）：对象交回、账目零污染。
    let overflow = pool.insert_for(B, fx.tracked(1));
    assert!(overflow.is_some(), "B 拒收必须把对象交回调用方");
    drop(overflow);
    assert_eq!(budget.held(), 60, "拒收零账目动作");
    assert_eq!(pool.metrics().core.dropped_overflow, 1);
    assert_eq!(budget.reserved_held(A), 0, "A 的保底未被 B 的压力侵占");

    // A 此时归还：认领走 A 自己的 reserve（B 满载不影响 A 的保底空间）。
    assert_eq!(pool.insert_for(A, fx.tracked(40)), None);
    assert_eq!(budget.reserved_held(A), 40);
    assert_eq!(budget.held(), 100);
    assert_eq!(pool.metrics().core.idle, 3);

    // A 借回自己的件（LIFO 顶 = A 刚归还件），B 的账目分毫不动。
    let h = pool.acquire_for(A);
    assert_eq!(h.cap, 40, "acquire_for(A) 命中 A 自己 reserve idle");
    assert_eq!(budget.reserved_held(A), 0);
    assert_eq!(budget.reserved_held(B), 20, "B 账不受 A 借还影响");
    assert_eq!(budget.elastic_held(), 40);
    drop(h);
    assert_eq!(budget.reserved_held(A), 40, "归还重认领回 A");
    assert_eq!(budget.held(), 100);

    assert_conservation(&budget);
    assert_counter_arithmetic(&budget);
    drop(pool);
    assert_eq!(budget.held(), 0);
    fx.assert_all_dropped();
}

// ---------------------------------------------------------------------------
// ③ B 借走 A 的 idle 槽（A 账精确回卷）→ B 归还按 B 重认领（归属迁移守恒）
// ---------------------------------------------------------------------------

#[test]
fn t3_cross_participant_borrow_migrates_ownership() {
    // 预期失败形态：若借出时未按槽上原 participant 回卷（如按当前 acquire 者
    // 回卷），A 的 reserve 账残留或 B 账被误扣（give_back_for 下溢 panic）；
    // 若归还按槽上旧 participant 重认领，B 的账不会增长。
    let fx = Fixture::new();
    let (pool, budget) = multi_pool(&fx, 1, 8, 4, 100, &[spec(50), spec(50)]);

    assert_eq!(pool.insert_for(A, fx.tracked(30)), None);
    assert_eq!(budget.reserved_held(A), 30);

    // B 借走 A 的 idle 槽：A 账精确回卷（借出期对象无账）。
    let h = pool.acquire_for(B);
    assert_eq!(h.cap, 30);
    assert_eq!(budget.reserved_held(A), 0, "A 账精确回卷（不残留）");
    assert_eq!(budget.reserved_held(B), 0);
    assert_eq!(budget.held(), 0);

    // B 归还按 B 重认领：归属分布迁移且总量守恒。
    drop(h);
    assert_eq!(budget.reserved_held(B), 30, "B 归还按 B 认领");
    assert_eq!(budget.reserved_held(A), 0);
    assert_eq!(budget.held(), 30);

    // 反向：A 借走 B 的件再归还，归属再次迁移。
    let h = pool.acquire_for(A);
    assert_eq!(h.cap, 30);
    assert_eq!(budget.reserved_held(B), 0);
    drop(h);
    assert_eq!(budget.reserved_held(A), 30);
    assert_eq!(budget.reserved_held(B), 0);

    assert_conservation(&budget);
    assert_counter_arithmetic(&budget);
    drop(pool);
    assert_eq!(budget.held(), 0);
    fx.assert_all_dropped();
}

// ---------------------------------------------------------------------------
// ④ reserve/elastic 两来源成功/拒收/回滚/drop 全守恒（held <= total 硬断言）
// ---------------------------------------------------------------------------

#[test]
fn t4_source_success_reject_rollback_drop_conservation() {
    let fx = Fixture::new();
    // total=110：A reserve 30 + B reserve 30 → elastic 50。
    let (pool, budget) = multi_pool(&fx, 1, 8, 4, 110, &[spec(30), spec(30)]);

    // 成功：A 落 reserve，再落 elastic；B 落 reserve。
    assert_eq!(pool.insert_for(A, fx.tracked(30)), None);
    assert_eq!(budget.granted_reserve(), 1, "首笔落 A reserve");
    assert_eq!(pool.insert_for(A, fx.tracked(50)), None);
    assert_eq!(budget.granted_elastic(), 1, "第二笔落 elastic");
    assert_eq!(pool.insert_for(B, fx.tracked(30)), None);
    assert_eq!(budget.held(), 110);
    assert_conservation(&budget);

    // 拒收：双源全满，对象交回、账目零污染。
    let overflow = pool.insert_for(B, fx.tracked(1));
    assert!(overflow.is_some());
    drop(overflow);
    assert_eq!(budget.held(), 110);
    assert_eq!(pool.metrics().core.dropped_overflow, 1);
    assert_conservation(&budget);
    assert_counter_arithmetic(&budget);

    // 回滚守恒：借出（按槽回卷）→ 归还重认领失败（对象丢弃 + 计数）。
    let h = pool.acquire_for(A);
    assert_eq!(budget.held(), 80, "借出回卷槽账");
    drop(h);
    // 归还认领 30：A reserve 满、elastic 满 → 重认领失败 = 丢弃 + dropped_overflow
    // （设计 §3 回池重认领失败语义：不借他人 reserve 名义入池）。
    assert_eq!(budget.held(), 80, "重认领失败零账目动作");
    assert_eq!(pool.metrics().core.dropped_overflow, 2);
    assert_eq!(budget.reserved_held(A), 30);
    assert_eq!(budget.reserved_held(B), 0, "B 的件被 A 借走后未归还成功");
    assert_eq!(budget.elastic_held(), 50);
    assert_conservation(&budget);

    // B 借走 A 的 reserve 件再归还（迁移回 B 账）。
    let h = pool.acquire_for(B);
    assert_eq!(budget.reserved_held(A), 0);
    assert_eq!(budget.held(), 50);
    drop(h);
    assert_eq!(budget.reserved_held(B), 30);
    assert_eq!(budget.held(), 80);
    assert_conservation(&budget);
    assert_counter_arithmetic(&budget);

    drop(pool);
    assert_eq!(budget.held(), 0, "池析构按槽回卷清零");
    assert_eq!(budget.reserved_held(A), 0);
    assert_eq!(budget.reserved_held(B), 0);
    assert_eq!(budget.elastic_held(), 0);
    fx.assert_all_dropped();
}

// ---------------------------------------------------------------------------
// ⑤ prune/resize/池 Drop 路径按槽三元组回卷：零泄漏零双卷
// ---------------------------------------------------------------------------

#[test]
fn t5_prune_resize_drop_release_by_slot_triple() {
    // 预期失败形态：prune/resize/Drop 漏回卷（held 残留）或双卷
    // （give_back_for 源账下溢 fail-fast panic / Σ账 != held）。
    //
    // 布局无关性：片起点随池地址复用漂移（模块文档口径），故用 idle_cap=8
    // ⇒ 8 片、片配额各 1——8 笔 insert 恰好铺满全部 8 片（链式占片与起点无
    // 关）；resize 到 4 ⇒ 新 cap 逐片 [1,1,1,1,0,0,0,0]，shard4-7 的 4 槽
    // 被**确定性地**裁掉（cap 按片下标绝对分布，不随起点旋转）。幸存者的
    // participant 组合随起点漂移，故按不变式断言（held == idle×件重）。
    let fx = Fixture::new();
    // total=400：A reserve 120 + B reserve 120 → elastic 160；件重统一 40。
    let (pool, budget) = multi_pool(&fx, 1, 8, 8, 400, &[spec(120), spec(120)]);

    // A×4（3 笔 Reserve + 1 笔 Elastic）+ B×4（同构）：8 槽铺满 8 片、双来源混合。
    for _ in 0..4 {
        assert_eq!(pool.insert_for(A, fx.tracked(40)), None);
        assert_eq!(pool.insert_for(B, fx.tracked(40)), None);
    }
    assert_eq!(budget.reserved_held(A), 120);
    assert_eq!(budget.reserved_held(B), 120);
    assert_eq!(budget.elastic_held(), 80);
    assert_eq!(budget.held(), 320);
    assert_eq!(pool.metrics().core.idle, 8);

    // prune：8 槽（双 participant × 双来源）一次清扫，逐槽回卷。
    let clock = MockClock::new();
    assert_eq!(pool.prune_idle_with_clock(Duration::ZERO, &clock), 8);
    assert_eq!(budget.held(), 0, "prune 零残留");
    assert_eq!(budget.reserved_held(A), 0);
    assert_eq!(budget.reserved_held(B), 0);
    assert_eq!(budget.elastic_held(), 0);
    assert_eq!(pool.metrics().pruned, 8);
    assert_eq!(fx.live.load(Ordering::SeqCst), 0, "prune 件已析构");
    assert_conservation(&budget);
    assert_counter_arithmetic(&budget);

    // 重建 8 槽后 resize 缩容：shard4-7 的 4 槽按槽三元组确定性裁掉。
    for _ in 0..4 {
        assert_eq!(pool.insert_for(A, fx.tracked(40)), None);
        assert_eq!(pool.insert_for(B, fx.tracked(40)), None);
    }
    assert_eq!(budget.held(), 320);
    pool.resize(ObjectPoolTuning {
        max: 8,
        idle_cap: 4,
    })
    .expect("resize 合法");
    assert_eq!(pool.metrics().core.idle, 4, "恰好 4 槽幸存");
    assert_eq!(
        budget.held(),
        4 * 40,
        "幸存槽账精确（漏卷偏大 / 双卷下溢 panic）"
    );
    assert_eq!(pool.metrics().core.dropped_overflow, 4, "裁剪走容量因计数");
    assert_eq!(fx.live.load(Ordering::SeqCst), 4, "被裁件已析构");
    assert_conservation(&budget);

    // 幸存槽再 prune：第二轮逐槽回卷清零。
    assert_eq!(pool.prune_idle_with_clock(Duration::ZERO, &clock), 4);
    assert_eq!(budget.held(), 0);
    assert_eq!(pool.metrics().pruned, 12);
    assert_eq!(fx.live.load(Ordering::SeqCst), 0);
    assert_conservation(&budget);

    drop(pool);
    assert_eq!(budget.held(), 0, "池 Drop 按槽回卷清零");
    fx.assert_all_dropped();
}

// ---------------------------------------------------------------------------
// ⑥ 兼容池 acquire_for/insert_for 错 participant fail-fast 拒收
// ---------------------------------------------------------------------------

#[test]
fn t6_compat_pool_rejects_mismatched_participant() {
    let fx = Fixture::new();
    let budget = TieredByteBudget::new(100, &[spec(60), spec(40)]);
    let pool =
        ObjectPool::with_tiered_byte_quota(8, 4, fx.factory(20), Arc::clone(&budget), 1, weight_of);

    // 绑定 participant 本身可用（兼容配对：acquire_for(P=绑定值) ≡ acquire）。
    let h = pool.acquire_for(1);
    drop(h);
    assert_eq!(budget.reserved_held(1), 20);

    // 错 participant fail-fast（运行期错误，不静默改绑）。
    for wrong in [0usize, 2] {
        let err = expect_panic(catch_quiet(|| pool.acquire_for(wrong)));
        assert!(
            panic_message(&err).contains("participant"),
            "拒收信息必须点名 participant：{:?}",
            panic_message(&err)
        );
        let err = expect_panic(catch_quiet(|| pool.insert_for(wrong, fx.tracked(1))));
        assert!(panic_message(&err).contains("participant"));
    }

    // 既有单 participant API 零变化：acquire/insert 照常工作、认领走绑定值。
    let h = pool.acquire();
    drop(h);
    assert_eq!(pool.insert(fx.tracked(20)), None);
    assert_eq!(budget.reserved_held(1), 40);
    assert_conservation(&budget);

    // 无 tiered 绑定的池没有 participant 维度：acquire_for fail-fast。
    let plain = ObjectPool::new(4, 2, fx.factory(1));
    let err = expect_panic(catch_quiet(|| plain.acquire_for(0)));
    assert!(panic_message(&err).contains("participant"));

    // 多 participant 池反过来拒收无 participant 的既有 API（禁按默认改绑）。
    let (multi, mbudget) = multi_pool(&fx, 1, 8, 4, 100, &[spec(50), spec(50)]);
    let err = expect_panic(catch_quiet(|| multi.acquire()));
    assert!(panic_message(&err).contains("participant"));
    let err = expect_panic(catch_quiet(|| multi.insert(fx.tracked(1))));
    assert!(panic_message(&err).contains("participant"));
    assert_eq!(mbudget.held(), 0);

    drop(pool);
    drop(multi);
    assert_eq!(budget.held(), 0);
    fx.assert_all_dropped();
}

// ---------------------------------------------------------------------------
// ⑦ insert_for 认领/失败丢弃守恒
// ---------------------------------------------------------------------------

#[test]
fn t7_insert_for_claim_and_failure_conservation() {
    let fx = Fixture::new();
    // total=50：A reserve 30 + B reserve 20 → elastic 0。
    let (pool, budget) = multi_pool(&fx, 1, 8, 4, 50, &[spec(30), spec(20)]);

    // 成功：认领精确落在声明 participant。
    assert_eq!(pool.insert_for(A, fx.tracked(30)), None);
    assert_eq!(budget.reserved_held(A), 30);
    assert_eq!(budget.held(), 30);

    // 失败（字节预算满）：对象交回、账目零污染、容量因计数。
    let overflow = pool.insert_for(A, fx.tracked(20));
    assert!(overflow.is_some(), "A 超额必须交回对象");
    assert_eq!(budget.reserved_held(A), 30, "失败认领零残留");
    assert_eq!(budget.held(), 30);
    assert_eq!(pool.metrics().core.dropped_overflow, 1);
    drop(overflow);
    assert_conservation(&budget);
    assert_counter_arithmetic(&budget);

    // B 的独立保底不受 A 失败影响。
    assert_eq!(pool.insert_for(B, fx.tracked(20)), None);
    assert_eq!(budget.reserved_held(B), 20);
    assert_eq!(budget.held(), 50);

    drop(pool);
    assert_eq!(budget.held(), 0);
    fx.assert_all_dropped();
}

// ---------------------------------------------------------------------------
// ⑧ 既有单 participant 行为零变化（旧构造 vs 新构造单 participant 对拍）
// ---------------------------------------------------------------------------

#[test]
fn t8_single_participant_behavior_unchanged() {
    // 同一操作序列在 with_tiered_byte_quota（旧）与
    // with_tiered_byte_budget_multi 单 participant（新）下结果逐字段一致。
    let specs = [spec(60)];
    let fx_o = Fixture::new();
    let fx_n = Fixture::new();

    let old_budget = TieredByteBudget::new(100, &specs);
    let old = ObjectPool::with_tiered_byte_quota(
        8,
        2,
        fx_o.factory(30),
        Arc::clone(&old_budget),
        0,
        weight_of,
    );
    let (new, new_budget) = multi_pool(&fx_n, 30, 8, 2, 100, &specs);

    // 序列 1：insert 30（Reserve）。
    assert_eq!(old.insert(fx_o.tracked(30)), None);
    assert_eq!(new.insert_for(0, fx_n.tracked(30)), None);
    assert_eq!(old_budget.reserved_held(0), 30);
    assert_eq!(new_budget.reserved_held(0), 30);

    // 序列 2：insert 40（reserve 余 30 不足 → elastic 40 恰好）。
    assert_eq!(old.insert(fx_o.tracked(40)), None);
    assert_eq!(new.insert_for(0, fx_n.tracked(40)), None);
    assert_eq!(old_budget.elastic_held(), 40);
    assert_eq!(new_budget.elastic_held(), 40);
    assert_eq!(old_budget.held(), 70);
    assert_eq!(new_budget.held(), 70);

    // 序列 3：acquire 命中（LIFO 取 40 件）→ 归还重认领 elastic。
    let ho = old.acquire();
    let hn = new.acquire_for(0);
    assert_eq!(ho.cap, 40);
    assert_eq!(hn.cap, 40);
    assert_eq!(old_budget.held(), 30);
    assert_eq!(new_budget.held(), 30);
    drop(ho);
    drop(hn);
    assert_eq!(old_budget.held(), 70);
    assert_eq!(new_budget.held(), 70);
    assert_eq!(old.metrics().reused, 1);
    assert_eq!(new.metrics().reused, 1);

    // 序列 4：prune 清空。
    let clock = MockClock::new();
    assert_eq!(old.prune_idle_with_clock(Duration::ZERO, &clock), 2);
    assert_eq!(new.prune_idle_with_clock(Duration::ZERO, &clock), 2);
    assert_eq!(old_budget.held(), 0);
    assert_eq!(new_budget.held(), 0);

    // 序列 5：insert 60（Reserve）→ acquire 归还往返。
    assert_eq!(old.insert(fx_o.tracked(60)), None);
    assert_eq!(new.insert_for(0, fx_n.tracked(60)), None);
    let ho = old.acquire();
    let hn = new.acquire_for(0);
    drop(ho);
    drop(hn);
    assert_eq!(old_budget.reserved_held(0), 60);
    assert_eq!(new_budget.reserved_held(0), 60);

    // 全字段对拍：指标快照 + 账本读数 + 计数器。
    assert_eq!(old.metrics(), new.metrics(), "指标快照必须逐字段一致");
    assert_eq!(old_budget.held(), new_budget.held());
    assert_eq!(old_budget.reserved_held(0), new_budget.reserved_held(0));
    assert_eq!(old_budget.elastic_held(), new_budget.elastic_held());
    assert_eq!(old_budget.attempts(), new_budget.attempts());
    assert_eq!(old_budget.granted(), new_budget.granted());
    assert_eq!(old_budget.rejected(), new_budget.rejected());

    drop(old);
    drop(new);
    assert_eq!(old_budget.held(), 0);
    assert_eq!(new_budget.held(), 0);
    fx_o.assert_all_dropped();
    fx_n.assert_all_dropped();
}
