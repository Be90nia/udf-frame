//! 冒烟入口：每 cell 1 轮全 8 臂（每臂独立子进程 + 1 轮进程内预热），出全
//! cell CSV（列与 bench 正式模式完全一致），仅验管线出数、数值不进统计。
//! 用法：`smoke [--child ...] OUT_DIR`
use std::fs;
use std::io::{BufWriter, Write};
use std::sync::Mutex;
use std::time::Instant;

use phase3_factorial_harness::plan::{balanced_orders, formal_cells};
use phase3_factorial_harness::procmon::snapshot;
use phase3_factorial_harness::runner::{child_main, run_child_round, OUT_FIELDS, RoundSpec};
use phase3_factorial_harness::ALL_ARMS;

const SEED: u64 = 20261226;

fn append_line(w: &Mutex<BufWriter<fs::File>>, line: &str) {
    let mut g = w.lock().expect("writer lock");
    writeln!(g, "{line}").expect("write line");
    g.flush().expect("flush line");
}

fn main() {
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
    let exe = std::env::current_exe().expect("current exe");
    let mut cols: Vec<&str> = vec![
        "cell", "round", "arm", "clean", "cargo_before", "rustc_before", "cargo_after",
        "rustc_after", "child_wall_ms",
    ];
    cols.extend(OUT_FIELDS.iter());
    let header = cols.join(",");
    let t_all = Instant::now();
    let mut cell_lines: Vec<String> = Vec::new();
    for cell in formal_cells() {
        let name = cell.name();
        let t0 = Instant::now();
        let spec = RoundSpec::from_cell(cell);
        let order = &balanced_orders(SEED, 1)[0];
        let csv_path = format!("{out_dir}/rounds_{name}.csv");
        let writer = Mutex::new(BufWriter::new(fs::File::create(&csv_path).expect("create csv")));
        append_line(&writer, &header);
        let pairs_path = format!("{out_dir}/pairs_{name}.csv");
        let pwriter = Mutex::new(BufWriter::new(
            fs::File::create(&pairs_path).expect("create pairs csv"),
        ));
        append_line(&pwriter, "cell,round,all_clean,base_overflow,min_clean_arms");
        let mut clean_counts = 0usize;
        let mut base_overflow = 0u64;
        for &arm_idx in order {
            let arm = ALL_ARMS[arm_idx as usize];
            let sb = snapshot();
            let (out, wall) = run_child_round(&exe, &spec, arm);
            let sa = snapshot();
            let clean = sb.rustc == 0 && sb.cargo == 0 && sa.rustc == 0 && sa.cargo == 0;
            if clean {
                clean_counts += 1;
            }
            if arm.as_str() == "C0P0B0" {
                base_overflow = out.dropped_overflow;
            }
            let mut vals: Vec<String> = vec![
                name.clone(),
                "1".to_string(),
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
        append_line(
            &pwriter,
            &format!(
                "{name},1,{},0,{clean_counts}",
                usize::from(clean_counts == 8)
            ),
        );
        let line = format!(
            "{name},arms=8/8,clean={clean_counts},base_overflow={base_overflow},elapsed_s={:.1}",
            t0.elapsed().as_secs_f64()
        );
        println!("[smoke-cell] {line}");
        cell_lines.push(line);
    }
    println!(
        "[smoke-done] cells={} wall_s={:.1}\n{}",
        formal_cells().len(),
        t_all.elapsed().as_secs_f64(),
        cell_lines.join("\n")
    );
}
