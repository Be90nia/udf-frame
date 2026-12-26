//! 冒烟入口：每 cell 2 轮全 4 臂（每臂独立子进程 + 1 轮进程内预热），出全
//! cell CSV（列与 bench 正式模式完全一致），仅验管线出数、数值不进统计。
//! 环境门（PREREG §5）：TRACKR_SMOKE=1 必须显式设置，否则拒绝运行；输出目录
//! 写入 SMOKE 哨兵文件；子进程继承 TRACKR_SMOKE=1（防误当正式数据）。
//! 用法：`smoke OUT_DIR`
use std::fs;
use std::io::{BufWriter, Write};
use std::sync::Mutex;
use std::time::Instant;

use reserve_sensitivity_harness::ALL_ARMS;
use reserve_sensitivity_harness::plan::{balanced_orders, formal_cells};
use reserve_sensitivity_harness::procmon::snapshot;
use reserve_sensitivity_harness::runner::{OUT_FIELDS, RoundSpec, child_main, run_child_round};

const SEED: u64 = 20261226;
const SMOKE_ROUNDS: usize = 2;

fn append_line(w: &Mutex<BufWriter<fs::File>>, line: &str) {
    let mut g = w.lock().expect("writer lock");
    writeln!(g, "{line}").expect("write line");
    g.flush().expect("flush line");
}

fn main() {
    if std::env::var("TRACKR_SMOKE").as_deref() != Ok("1") {
        panic!(
            "smoke requires TRACKR_SMOKE=1 in env (guard against mistaking smoke for formal data)"
        );
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(|s| s.as_str()) == Some("--child") {
        std::process::exit(child_main(&args[1..]));
    }
    let out_dir = args
        .first()
        .filter(|s| !s.starts_with('-'))
        .expect("usage: smoke OUT_DIR")
        .clone();
    fs::create_dir_all(&out_dir).expect("create out dir");
    fs::write(
        format!("{out_dir}/SMOKE"),
        "TRACKR_SMOKE=1 smoke output; never enters formal statistics (PREREG §5)\n",
    )
    .expect("write SMOKE sentinel");
    let exe = std::env::current_exe().expect("current exe");
    let mut cols: Vec<&str> = vec![
        "cell",
        "round",
        "arm",
        "clean",
        "cargo_before",
        "rustc_before",
        "cargo_after",
        "rustc_after",
        "child_wall_ms",
    ];
    cols.extend(OUT_FIELDS.iter());
    let header = cols.join(",");
    let t_all = Instant::now();
    let mut cell_lines: Vec<String> = Vec::new();
    for cell in formal_cells() {
        let name = cell.name();
        let t0 = Instant::now();
        let spec = RoundSpec::from_cell(cell);
        let orders = balanced_orders(SEED, SMOKE_ROUNDS);
        let csv_path = format!("{out_dir}/rounds_{name}.csv");
        let writer = Mutex::new(BufWriter::new(
            fs::File::create(&csv_path).expect("create csv"),
        ));
        append_line(&writer, &header);
        let pairs_path = format!("{out_dir}/pairs_{name}.csv");
        let pwriter = Mutex::new(BufWriter::new(
            fs::File::create(&pairs_path).expect("create pairs csv"),
        ));
        append_line(
            &pwriter,
            "cell,round,all_clean,base_overflow,min_clean_arms",
        );
        let mut rounds_ok = 0usize;
        let mut base_overflow = 0u64;
        for (r, order) in orders.iter().enumerate() {
            let mut clean_counts = 0usize;
            for &arm_idx in order {
                let arm = ALL_ARMS[arm_idx as usize];
                let sb = snapshot();
                let (out, wall) = run_child_round(&exe, &spec, arm);
                let sa = snapshot();
                let clean = sb.rustc == 0 && sb.cargo == 0 && sa.rustc == 0 && sa.cargo == 0;
                if clean {
                    clean_counts += 1;
                }
                if arm.as_str() == "FLAT" {
                    base_overflow = out.dropped_overflow;
                }
                let mut vals: Vec<String> = vec![
                    name.clone(),
                    (r + 1).to_string(),
                    arm.as_str().to_string(),
                    usize::from(clean).to_string(),
                    sb.cargo.to_string(),
                    sb.rustc.to_string(),
                    sa.cargo.to_string(),
                    sa.rustc.to_string(),
                    wall.to_string(),
                ];
                for part in out.to_json().split(';') {
                    vals.push(part.split_once('=').expect("json k=v").1.to_string());
                }
                append_line(&writer, &vals.join(","));
            }
            let all_clean = clean_counts == ALL_ARMS.len();
            if all_clean {
                rounds_ok += 1;
            }
            append_line(
                &pwriter,
                &format!(
                    "{name},{},{},{base_overflow},{clean_counts}",
                    r + 1,
                    usize::from(all_clean),
                ),
            );
        }
        let line = format!(
            "{name},rounds={SMOKE_ROUNDS},arms={}/{},clean_rounds={rounds_ok},base_overflow={base_overflow},elapsed_s={:.1}",
            ALL_ARMS.len(),
            ALL_ARMS.len(),
            t0.elapsed().as_secs_f64()
        );
        println!("[smoke-cell] {line}");
        cell_lines.push(line);
    }
    println!(
        "[smoke-done] TRACKR_SMOKE=1 (not formal data) cells={} elapsed_s={:.1}\n{}",
        formal_cells().len(),
        t_all.elapsed().as_secs_f64(),
        cell_lines.join("\n")
    );
}
