//! infra_config bench：config 域 merge/load/save（issue#256）。
//!
//! 独立 [[bench]] target——config-json/config-toml 不在 infra 目标的
//! required-features 并集内，单开目标避免扩大既有七 feature 正典面（manifest
//! 测量口径第 1 条不漂移）。required-features = ["config-json", "config-toml"]
//! （Cargo.toml [[bench]] 段声明）。
//!
//! 覆盖（issue#256 config 域缺口）：merge 浅/深/覆盖率、load 大小梯度、
//! JSON/TOML 双格式、save（原子写路径）。**并发读写臂不设**：ConfigFile 是
//! 一次性 builder（装配 → load 消费），无共享句柄可并发——契约不允许的面
//! 不造假负载；save 的原子性（temp+rename）已内含于 save 臂读数。
//!
//! 口径：系统全局分配器（**纯计时**——本 target 不装 CountingAllocator，
//! 与 infra 目标的含计量口径分离，分配原子开销不进本面读数）。
//!
//! 跑法：`cargo +1.96.0 bench -p udf-skeleton-infra --no-default-features \
//!   --features config-json,config-toml --bench infra_config`

use std::path::Path;
use std::time::Duration;

use criterion::{Criterion, Throughput, black_box, criterion_group, criterion_main};
use serde_json::{Value, json};

use skeleton_infra::{ConfigFile, load_toml, save_toml};

/// 临时件目录（journal bench 同款纪律：crate 构建隔离目录，禁系统 TEMP）。
const DIR: &str = "../../target-iso/bench-config-256";

/// n 键平面对象（浅层；约 34B/键）。
fn flat_object(n: usize) -> Value {
    let map: serde_json::Map<String, Value> = (0..n)
        .map(|i| (format!("key_{i}"), json!(i as u64)))
        .collect();
    Value::Object(map)
}

/// depth 层嵌套——**线性链**（每层 1 键嵌套 + 1 个叶子兄弟）。禁指数扇出：
/// f^depth 会在深层把夹具做成百万节点树（merge 递归 + clone 全量放大，
/// dry-run 实测卡死）。深层维度的成本在递归深度，不在扇出宽度。
fn deep_object(depth: usize) -> Value {
    let mut cur = json!({"leaf": 1u64});
    for _ in 0..depth {
        cur = json!({"a": cur, "b": 1u64});
    }
    cur
}

fn config_merge_load_save(c: &mut Criterion) {
    let mut group = c.benchmark_group("config_merge_load_save");
    group.sample_size(30);
    group.warm_up_time(Duration::from_millis(300));
    group.measurement_time(Duration::from_secs(1));

    // merge 形态：浅 2 层 × 覆盖率两臂（不相交 = 折并路径；全重叠 = 覆盖
    // 替换路径）；深层 2 层（嵌套递归折并）。
    let base_small = flat_object(512);
    let over_disjoint = {
        let mut m = serde_json::Map::new();
        for i in 0..512 {
            m.insert(format!("other_{i}"), json!(i as u64));
        }
        Value::Object(m)
    };
    let over_overlap = flat_object(512); // 同键集 ⇒ 全覆盖替换
    let deep_base = deep_object(64);
    let deep_over = deep_object(64);

    group.throughput(Throughput::Elements(512));
    group.bench_function("merge_disjoint_2layer_512keys", |b| {
        b.iter(|| {
            ConfigFile::<Value>::new()
                .layer(black_box(base_small.clone()))
                .layer(black_box(over_disjoint.clone()))
                .load()
                .expect("merge ok")
        })
    });
    group.bench_function("merge_overlap_2layer_512keys", |b| {
        b.iter(|| {
            ConfigFile::<Value>::new()
                .layer(black_box(base_small.clone()))
                .layer(black_box(over_overlap.clone()))
                .load()
                .expect("merge ok")
        })
    });
    group.bench_function("merge_deep_8layer_x2", |b| {
        b.iter(|| {
            ConfigFile::<Value>::new()
                .layer(black_box(deep_base.clone()))
                .layer(black_box(deep_over.clone()))
                .load()
                .expect("deep merge ok")
        })
    });

    // load 大小梯度（文件层读入 + 折并 + 反序列化）：512 键 / 2048 键。
    // 夹具文件在计时区段外写好（热读路径——OS 文件缓存口径）。
    std::fs::create_dir_all(DIR).expect("mkdir bench-config-256");
    let small_path = Path::new(DIR).join("load-small.json");
    let large_path = Path::new(DIR).join("load-large.json");
    ConfigFile::save(&flat_object(512), &small_path).expect("seed small");
    ConfigFile::save(&flat_object(2048), &large_path).expect("seed large");

    group.throughput(Throughput::Elements(512));
    group.bench_function("load_json_512keys", |b| {
        b.iter(|| {
            ConfigFile::<Value>::new()
                .file_layer(black_box(&small_path))
                .expect("file read ok")
                .load()
                .expect("load ok")
        })
    });
    group.throughput(Throughput::Elements(2048));
    group.bench_function("load_json_2048keys", |b| {
        b.iter(|| {
            ConfigFile::<Value>::new()
                .file_layer(black_box(&large_path))
                .expect("file read ok")
                .load()
                .expect("load ok")
        })
    });

    // save（原子写：temp + rename 语义面）——2048 键平面对象。
    let save_path = Path::new(DIR).join("save-large.json");
    let _ = std::fs::remove_file(&save_path);
    group.bench_function("save_json_atomic_2048keys", |b| {
        b.iter(|| ConfigFile::save(black_box(&flat_object(2048)), &save_path).expect("save ok"))
    });
    let _ = std::fs::remove_file(&save_path);

    // TOML 面：load_toml/save_toml 捷径（512 键）。
    let toml_path = Path::new(DIR).join("load-small.toml");
    let _ = std::fs::remove_file(&toml_path);
    save_toml(&base_small, &toml_path).expect("seed toml");
    group.bench_function("load_toml_512keys", |b| {
        b.iter(|| load_toml::<Value>(black_box(&toml_path)).expect("toml load ok"))
    });
    let toml_save_path = Path::new(DIR).join("save-small.toml");
    let _ = std::fs::remove_file(&toml_save_path);
    group.bench_function("save_toml_512keys", |b| {
        b.iter(|| save_toml(black_box(&base_small), &toml_save_path).expect("toml save ok"))
    });
    let _ = std::fs::remove_file(&toml_save_path);

    let _ = std::fs::remove_file(&small_path);
    let _ = std::fs::remove_file(&large_path);
    let _ = std::fs::remove_file(&toml_path);
    let _ = std::fs::remove_dir(DIR);

    group.finish();
}

criterion_group!(benches, config_merge_load_save);
criterion_main!(benches);
