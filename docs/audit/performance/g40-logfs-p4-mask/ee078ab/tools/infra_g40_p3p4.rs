//! 实验 TU（iso 内，不入库）：#266 缺口 P3（G40-2 flush 策略分账）+ P4
//! （G40-6 mask_secrets on/off 热路径成本配对）补证臂。零产品码。
//!
//! 预注册：`verify/2026-12-20-final/p3-flush/prereg.md` 与
//! `verify/2026-12-20-final/p4-mask/prereg.md`（采集前冻结，本文件 SHA256
//! 钉值断言；任何改动 = 新修订版，禁就地改）。
//!
//! S1 纪律：本文件无组级装置闸（一切 assert 只在 bench_function 闭包体内或
//! body_ran 门控的组后段）——任意单臂过滤运行安全（canonical
//! infra_observability 的 G33 闸事故不复现）。
//!
//! 臂语义（全部 std::io 真实文件，根在 `../../target-iso/bench-logx-g40p3p4/`）：
//! - P3 组 `g40_flush_strategy`（固定批量采样，判读用 sample.json 自算 per-op，
//!   criterion estimates 单位不符弃用——gh-333 同款）：
//!   ① `flushalways_line_128b`：FileSink 逐行 write+flush（产品唯一现役策略，
//!      logx.rs:1313-1325 语义：write 即 flush、非 sync_all）；
//!   ② `flushauto_batch_128b`：FileSinkWriter 64 片段缓冲、一次 flush 提交
//!      （产品批量提交形态：8KiB 一记录一屏障；台账 P3 建议形态）；
//!   ③ `flushnever_raw_128b`：raw BufWriter 逐行 write、全程零显式 flush
//!      （无耐久契约地板：8KiB 阈值 OS 写恒在，FlushFileBuffers 只在计时外
//!      Drop 时发生）。
//!   每 iteration 恒写 8192B（64×128B），字节共模，唯一差异变量 = 显式 flush
//!   次数（64 / 1 / 0 per iteration）。
//! - P4 组 `g40_mask_commit`（标准 b.iter，estimates median 为准）：
//!   `maskon_commit_128b` ↔ `maskoff_commit_128b`：FileSinkWriter::with_secrets
//!   (8 规则，事件含命中) vs ::new——同一事件字节、同一 sink 文件，唯一差异 =
//!   finish() 内联掩码步；4KiB 档同形（掩码成本随字节放大）；
//!   `maskon_api_128b` ↔ `maskoff_api_128b`：mask_secrets 8 规则命中 vs 空表
//!   （隔离步成本锚——A1 裁决「mask 臂只接受同 TU 配对判定」的本单兑付）。
//!
//! 跑法（采集驱动逐臂单过滤直调 exe，AB/BA 轮换）：
//! `cargo +1.96.0 bench -p udf-skeleton-infra --no-default-features \
//!   --features log --bench infra_g40_p3p4 -- <filter>`

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use criterion::{black_box, criterion_group, criterion_main, Criterion, Throughput};
use skeleton_infra::logx::{mask_secrets, FileSink, FileSinkWriter};

/// 本单隔离根（相对 bench 进程 cwd = 包根）：与 canonical bench 目录互不相交，
/// 落 iso 内（主仓零污染）。
const DIR: &str = "../../target-iso/bench-logx-g40p3p4";

/// 128B 行（无换行——logx 记录边界 = write 调用边界，非换行）。
fn line128() -> String {
    let mut s = "payload sec3 ".to_string();
    s.extend(std::iter::repeat('x').take(128 - s.len()));
    debug_assert_eq!(s.len(), 128);
    s
}

/// 4096B 行（同内容形状，掩码扫描成本随字节放大）。
fn line4096() -> String {
    let mut s = "payload sec3 ".to_string();
    s.extend(std::iter::repeat('x').take(4096 - s.len()));
    debug_assert_eq!(s.len(), 4096);
    s
}

/// 8 条掩码规则（sec0..sec7；与 canonical 臂同族）。
fn secrets8() -> Vec<String> {
    (0..8).map(|i| format!("sec{i}")).collect()
}

/// 非 FileSink 管理的裸目录：显式 0700（unix）——禁 create_dir_all 默认 0755
/// （CI unix 必红，seed_rotation_root 同款纪律）。
fn ensure_dir_private(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        let mut b = std::fs::DirBuilder::new();
        b.mode(0o700);
        b.recursive(true).create(path).expect("bench dir create");
    }
    #[cfg(not(unix))]
    {
        std::fs::DirBuilder::new().recursive(true).create(path).expect("bench dir create");
    }
}

// ---- P3：flush 策略三臂（固定批量：sample.json 自算 per-op，限写盘总量）----

fn g40_flush_strategy(c: &mut Criterion) {
    let mut group = c.benchmark_group("g40_flush_strategy");
    group.sample_size(20);
    group.warm_up_time(Duration::from_millis(50));
    group.measurement_time(Duration::from_millis(300));

    let line = line128();
    /// 每样本固定 iteration 数（gh-333 预注册纪律：criterion 自适应 iters 会随
    /// 臂漂移；固定批量把每 invocation 写盘钉在 MB 量级）。
    const N_ALWAYS: u64 = 64; // 64 iter × 8KiB = 512KiB/样本（屏障主导，慢）
    const N_BATCH: u64 = 192; // 192 × 8KiB = 1.5MiB/样本
    const N_NEVER: u64 = 384; // 384 × 8KiB = 3MiB/样本
    const LINES_PER_ITER: usize = 64;

    // ① 产品逐行 flush（FileSink::write_all 即 write+flush，logx 现役策略）。
    let body_always = AtomicBool::new(false);
    let mut sink_line = FileSink::new(format!("{DIR}/line")).expect("filesink line root");
    group.bench_function("flushalways_line_128b", |b| {
        body_always.store(true, Ordering::Relaxed);
        b.iter_custom(|_| {
            let t0 = Instant::now();
            for _ in 0..N_ALWAYS {
                for _ in 0..LINES_PER_ITER {
                    std::io::Write::write_all(&mut sink_line, black_box(line.as_bytes()))
                        .expect("always write ok");
                }
            }
            t0.elapsed()
        })
    });

    // ② 产品批量提交（FileSinkWriter 64 片段一次 flush = 一记录一屏障）。
    //    缓冲稳态零再分配（clear 保留容量；掩码空表路径）。
    let body_batch = AtomicBool::new(false);
    let sink_batch = std::sync::Arc::new(FileSink::new(format!("{DIR}/batch")).expect("filesink batch root"));
    let mut w_batch = FileSinkWriter::new(sink_batch.clone());
    group.bench_function("flushauto_batch_128b", |b| {
        body_batch.store(true, Ordering::Relaxed);
        b.iter_custom(|_| {
            let t0 = Instant::now();
            for _ in 0..N_BATCH {
                for _ in 0..LINES_PER_ITER {
                    std::io::Write::write(&mut w_batch, black_box(line.as_bytes()))
                        .expect("batch write ok");
                }
                std::io::Write::flush(&mut w_batch).expect("batch commit ok");
            }
            t0.elapsed()
        })
    });

    // ③ 无耐久契约地板（raw BufWriter，全程零显式 flush；计时外 Drop 收尾）。
    let body_never = AtomicBool::new(false);
    ensure_dir_private(std::path::Path::new(&format!("{DIR}/never")));
    let file = {
        let mut o = std::fs::OpenOptions::new();
        o.append(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            o.mode(0o600);
        }
        o.open(format!("{DIR}/never/bench.log")).expect("never file open")
    };
    let mut w_never = std::io::BufWriter::new(file);
    group.bench_function("flushnever_raw_128b", |b| {
        body_never.store(true, Ordering::Relaxed);
        b.iter_custom(|_| {
            let t0 = Instant::now();
            for _ in 0..N_NEVER {
                for _ in 0..LINES_PER_ITER {
                    std::io::Write::write_all(&mut w_never, black_box(line.as_bytes()))
                        .expect("never write ok");
                }
            }
            t0.elapsed()
        })
    });

    group.finish();

    // body_ran 门控装置闸（S1 安全：过滤未跑的臂不核对）。
    if body_always.load(Ordering::Relaxed) {
        assert_eq!(sink_line.dropped_lines(), 0, "always 臂禁有丢弃");
    }
    if body_batch.load(Ordering::Relaxed) {
        assert_eq!(sink_batch.dropped_lines(), 0, "batch 臂禁有丢弃");
    }
    drop(w_never); // 计时外收尾：BufWriter Drop 残余缓冲 flush
    drop(sink_line);
    drop(sink_batch);
}

// ---- P4：mask_secrets on/off 热路径成本配对（标准 b.iter，estimates 为准）----

fn g40_mask_commit(c: &mut Criterion) {
    let mut group = c.benchmark_group("g40_mask_commit");
    group.sample_size(20);
    group.warm_up_time(Duration::from_millis(100));
    group.measurement_time(Duration::from_millis(300));

    let line128 = line128();
    let line4k = line4096();
    let secrets = secrets8();
    let refs: Vec<&str> = secrets.iter().map(String::as_str).collect();

    // S1 安全的组级前置闸（纯计算、不依赖 criterion 状态，任意过滤可执行）：
    // 钉死「ON 臂真命中替换、OFF 行真无星号」——防夹具断假绿。
    assert!(mask_secrets(&line128, &refs).contains("***"), "128B hit 线必须真命中");
    assert!(mask_secrets(&line4k, &refs).contains("***"), "4KiB hit 线必须真命中");
    assert!(!line128.contains('*') && !line4k.contains('*'), "原始行禁含星号");

    // 共享 sink：on/off 两臂写同一文件（IO 共模，配对差分只剩掩码步）。
    let sink = std::sync::Arc::new(FileSink::new(format!("{DIR}/commit")).expect("filesink commit root"));
    let mut w_on128 = FileSinkWriter::with_secrets(sink.clone(), secrets.clone());
    let mut w_off128 = FileSinkWriter::new(sink.clone());
    let mut w_on4k = FileSinkWriter::with_secrets(sink.clone(), secrets.clone());
    let mut w_off4k = FileSinkWriter::new(sink.clone());

    macro_rules! commit_arm {
        ($name:literal, $writer:expr, $line:expr, $bytes:expr) => {{
            let body = std::sync::Arc::new(AtomicBool::new(false));
            let flag = body.clone();
            group.throughput(Throughput::Bytes($bytes));
            group.bench_function($name, |b| {
                body.store(true, Ordering::Relaxed);
                b.iter(|| {
                    std::io::Write::write($writer, black_box($line.as_bytes()))
                        .expect("commit write ok");
                    std::io::Write::flush($writer).expect("commit flush ok");
                })
            });
            flag
        }};
    }

    let f_on128 = commit_arm!("maskon_commit_128b", &mut w_on128, line128, 128);
    let f_off128 = commit_arm!("maskoff_commit_128b", &mut w_off128, line128, 128);
    let f_on4k = commit_arm!("maskon_commit_4kib", &mut w_on4k, line4k, 4096);
    let f_off4k = commit_arm!("maskoff_commit_4kib", &mut w_off4k, line4k, 4096);

    // 隔离步成本锚（同 TU 配对——A1 裁决的合规形态；canonical 绝对值不比）。
    group.throughput(Throughput::Bytes(128));
    group.bench_function("maskon_api_128b", |b| {
        b.iter(|| mask_secrets(black_box(line128.as_str()), &refs))
    });
    group.bench_function("maskoff_api_128b", |b| {
        b.iter(|| mask_secrets(black_box(line128.as_str()), &[]))
    });

    group.finish();

    // body_ran 门控装置闸：丢弃计数为零 + ON 臂落盘真含 *** 标记 / OFF 臂真无
    // （读末 8KiB，计时外一次性；防「掩码没真跑」的假数据）。
    let ran = |f: &std::sync::Arc<AtomicBool>| f.load(Ordering::Relaxed);
    if ran(&f_on128) || ran(&f_off128) || ran(&f_on4k) || ran(&f_off4k) {
        assert_eq!(sink.dropped_lines(), 0, "commit 臂禁有丢弃");
    }
    // commit 目录枚举取最新日志（FileSink 日名 log-YYYY-MM-DD.log，字典序=时间序）。
    let tail_has_marker = || -> bool {
        let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(format!("{DIR}/commit"))
            .expect("commit dir read")
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .collect();
        files.sort();
        assert!(!files.is_empty(), "commit 臂跑后必落文件");
        let mut f = std::fs::File::open(files.last().expect("non-empty")).expect("commit file reopen");
        let len = f.metadata().expect("commit meta").len();
        let start = len.saturating_sub(8192);
        std::io::Seek::seek(&mut f, std::io::SeekFrom::Start(start)).expect("seek");
        let mut buf = Vec::new();
        std::io::Read::read_to_end(&mut f, &mut buf).expect("read tail");
        buf.windows(3).any(|w| w == b"***")
    };
    if ran(&f_on128) || ran(&f_on4k) {
        assert!(tail_has_marker(), "ON 臂落盘必含 *** 标记");
    }
    if ran(&f_off128) || ran(&f_off4k) {
        assert!(!tail_has_marker(), "OFF 臂落盘禁含 *** 标记");
    }
    drop(w_on128);
    drop(w_off128);
    drop(w_on4k);
    drop(w_off4k);
    drop(sink);
}

criterion_group!(benches, g40_flush_strategy, g40_mask_commit);
criterion_main!(benches);
