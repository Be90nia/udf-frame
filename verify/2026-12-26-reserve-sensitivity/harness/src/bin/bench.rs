//! 正式采数入口：读 PREREG 参数文件 → 逐 cell 平衡轮转（每轮 4 臂独立子进程、
//! 轮前后进程表自检、重叠轮丢弃重采）→ rounds/pairs CSV + done 标记 + meta.json。
//! L3 停止规则（PREREG §3）：有效轮（clean 且 FLAT 臂 dropped_overflow>0）≥16，
//! 最多 24 轮，凑不满 = INCONCLUSIVE。结构照抄 ablation 模板 bench.rs。
//! 正式门禁：TRACKR_SMOKE=1 在环境里时拒绝启动（冒烟数据不得进正式结果）。
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufWriter, Write};
use std::sync::Mutex;
use std::time::Instant;

use reserve_sensitivity_harness::plan::{
    Cell, balanced_orders, formal_cells, verify_frozen_params,
};
use reserve_sensitivity_harness::procmon::snapshot;
use reserve_sensitivity_harness::runner::{RoundSpec, child_main, run_child_round};
use reserve_sensitivity_harness::{ALL_ARMS, read_params};

const L3_BASE_ARM: &str = "FLAT";

fn append_line(w: &Mutex<BufWriter<fs::File>>, line: &str) {
    let mut g = w.lock().expect("writer lock");
    writeln!(g, "{line}").expect("write line");
    g.flush().expect("flush line");
}

fn csv_header() -> String {
    let mut cols: Vec<&str> = vec![
        "cell",
        "round",
        "attempt",
        "arm",
        "clean",
        "cargo_before",
        "rustc_before",
        "cargo_after",
        "rustc_after",
        "child_wall_ms",
    ];
    cols.extend(reserve_sensitivity_harness::runner::OUT_FIELDS.iter());
    cols.join(",")
}

#[allow(clippy::too_many_arguments)]
fn row(
    cell: &str,
    round: usize,
    attempt: usize,
    arm: &str,
    clean: bool,
    sb: reserve_sensitivity_harness::procmon::ProcSnapshot,
    sa: reserve_sensitivity_harness::procmon::ProcSnapshot,
    wall_ms: u128,
    out_json: &str,
) -> String {
    let mut vals: Vec<String> = vec![
        cell.to_string(),
        round.to_string(),
        attempt.to_string(),
        arm.to_string(),
        usize::from(clean).to_string(),
        sb.cargo.to_string(),
        sb.rustc.to_string(),
        sa.cargo.to_string(),
        sa.rustc.to_string(),
        wall_ms.to_string(),
    ];
    for part in out_json.split(';') {
        vals.push(part.split_once('=').expect("json k=v").1.to_string());
    }
    vals.join(",")
}

fn write_meta(out_dir: &str, params: &BTreeMap<String, u64>, started: Instant) {
    let mut j = String::from("{\n");
    j.push_str("  \"params\": {");
    let mut first = true;
    for (k, v) in params {
        if !first {
            j.push(',');
        }
        first = false;
        j.push_str(&format!("\n    \"{k}\": {v}"));
    }
    j.push_str("\n  },\n");
    j.push_str(&format!(
        "  \"wall_secs\": {:.1},\n  \"finished\": true\n}}",
        started.elapsed().as_secs_f64()
    ));
    fs::write(format!("{out_dir}/meta.json"), j).expect("write meta.json");
}

fn run_cell(
    cell: Cell,
    params: &BTreeMap<String, u64>,
    out_dir: &str,
    exe: &std::path::Path,
    rounds_override: Option<usize>,
) -> (usize, usize, String) {
    let name = cell.name();
    let done_path = format!("{out_dir}/done_{name}.txt");
    if let Ok(prev) = fs::read_to_string(&done_path) {
        println!(
            "[skip] {name} already done: {} (delete to rerun)",
            prev.trim()
        );
        let parts: Vec<&str> = prev.trim().split(',').collect();
        let nc: usize = parts.first().and_then(|s| s.parse().ok()).unwrap_or(0);
        let status = parts.get(2).copied().unwrap_or("OK").to_string();
        return (nc, 0, status);
    }
    let is_l3 = cell.load.id() == "L3";
    let target = if is_l3 {
        params["l3_min_valid"] as usize
    } else {
        rounds_override.unwrap_or(params["rounds"] as usize)
    };
    let max_rounds = if is_l3 {
        rounds_override
            .map(|r| r.min(params["l3_max_rounds"] as usize))
            .unwrap_or(params["l3_max_rounds"] as usize)
    } else {
        rounds_override.unwrap_or(params["max_attempts_nonl3"] as usize)
    };
    let cell_idx = formal_cells()
        .iter()
        .position(|&c| c == cell)
        .expect("known cell");
    let orders = balanced_orders(params["seed"] + cell_idx as u64, max_rounds);
    let spec = RoundSpec::from_cell(cell);
    let csv_path = format!("{out_dir}/rounds_{name}.csv");
    let writer = Mutex::new(BufWriter::new(
        fs::File::create(&csv_path).expect("create csv"),
    ));
    append_line(&writer, &csv_header());
    let pairs_path = format!("{out_dir}/pairs_{name}.csv");
    let pwriter = Mutex::new(BufWriter::new(
        fs::File::create(&pairs_path).expect("create pairs csv"),
    ));
    append_line(
        &pwriter,
        "cell,round,attempt,all_clean,valid_l3,base_overflow,min_clean_arms",
    );

    let t_cell = Instant::now();
    let mut n_ok = 0usize; // clean rounds（L3: 有效轮）
    let mut n_short = 0usize;
    let mut round_no = 0usize;
    for (attempt, order) in orders.iter().enumerate() {
        if n_ok >= target || attempt >= max_rounds {
            break;
        }
        round_no += 1;
        let mut clean_counts = 0usize;
        let mut base_overflow = 0u64;
        for &arm_idx in order {
            let arm = ALL_ARMS[arm_idx as usize];
            let sb = snapshot();
            let (out, wall) = run_child_round(exe, &spec, arm);
            let sa = snapshot();
            let clean = sb.rustc == 0 && sb.cargo == 0 && sa.rustc == 0 && sa.cargo == 0;
            if clean {
                clean_counts += 1;
            }
            if arm.as_str() == L3_BASE_ARM {
                base_overflow = out.dropped_overflow;
            }
            let json = out.to_json();
            let line = row(
                &name,
                round_no,
                attempt,
                arm.as_str(),
                clean,
                sb,
                sa,
                wall,
                &json,
            );
            append_line(&writer, &line);
        }
        let all_clean = clean_counts == ALL_ARMS.len();
        let valid_l3 = all_clean && base_overflow > 0;
        append_line(
            &pwriter,
            &format!(
                "{name},{round_no},{attempt},{},{},{base_overflow},{clean_counts}",
                usize::from(all_clean),
                usize::from(valid_l3),
            ),
        );
        if is_l3 {
            if valid_l3 {
                n_ok += 1;
            }
        } else if all_clean {
            n_ok += 1;
        } else {
            n_short += 1;
        }
        println!(
            "[progress] {name} attempt={} ok={n_ok}/{target} elapsed_s={:.1}",
            attempt + 1,
            t_cell.elapsed().as_secs_f64()
        );
    }
    let status: String = if n_ok >= target {
        "OK".to_string()
    } else if is_l3 {
        "INCONCLUSIVE".to_string()
    } else {
        "SHORT".to_string()
    };
    fs::write(&done_path, format!("{n_ok},{n_short},{status}\n")).expect("write done");
    (n_ok, n_short, status)
}

fn main() {
    if std::env::var("TRACKR_SMOKE").as_deref() == Ok("1") {
        panic!(
            "TRACKR_SMOKE=1 set: refusing formal bench run (smoke data must not enter formal results)"
        );
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(|s| s.as_str()) == Some("--child") {
        std::process::exit(child_main(&args[1..]));
    }
    let mut rounds: Option<usize> = None;
    let mut cell_filter: Option<Vec<String>> = None;
    let mut out_dir = "../results".to_string();
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--rounds" => {
                rounds = Some(args[i + 1].parse().expect("--rounds N"));
                i += 2;
            }
            "--cell" => {
                cell_filter = Some(
                    args[i + 1]
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect(),
                );
                i += 2;
            }
            "--out" => {
                out_dir = args[i + 1].clone();
                i += 2;
            }
            other => panic!("unknown bench arg {other} (use --rounds N | --cell A,B | --out DIR)"),
        }
    }
    let manifest = env!("CARGO_MANIFEST_DIR");
    let params_path = format!("{manifest}/prereg_params.txt");
    let params = read_params(&params_path);
    verify_frozen_params(&params);
    fs::create_dir_all(&out_dir).expect("create out dir");
    let exe = std::env::current_exe().expect("current exe");
    let started = Instant::now();
    let mut summary: Vec<String> = Vec::new();
    for cell in formal_cells() {
        let name = cell.name();
        if let Some(list) = &cell_filter {
            if !list.contains(&name) {
                continue;
            }
        }
        let t0 = Instant::now();
        let (_ok, _short, status) = run_cell(cell, &params, &out_dir, &exe, rounds);
        summary.push(format!(
            "{name},{status},{:.1}s",
            t0.elapsed().as_secs_f64()
        ));
        println!(
            "[cell-done] {name} status={status} elapsed_s={:.1}",
            t0.elapsed().as_secs_f64()
        );
    }
    write_meta(&out_dir, &params, started);
    println!("[bench-done]\n{}", summary.join("\n"));
}
