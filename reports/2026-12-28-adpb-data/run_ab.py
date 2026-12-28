"""ADP-B A/B 采数驱动（PM 独占窗口运行）。支持 `python run_ab.py [formal_fixed|--smoke]`。"""
import json
import random
import subprocess
import sys
import time
from pathlib import Path

BASE = Path(__file__).resolve().parent
BIN = BASE / "target-ab-v5" / "release" / "adpb_bench.exe"
OUT = BASE / "results"
OUT.mkdir(parents=True, exist_ok=True)

CELLS = [
    ("ctx_c0_w16", 16),
    ("ctx_c2_w16", 16),
    ("ctx_c10_w16", 16),
    ("ctx_c2_w4", 4),
    ("flood_c0_w16", 16),
    ("flood_c2_w16", 16),
    ("flood_c2_w4", 4),
    ("pulse_c2_w16", 16),
]
ARMS = ["Q4", "Q32", "Q128", "SFIFO", "ADPB"]
BLOCKS = 20


def foreign_compilers_present():
    r = subprocess.run(["tasklist", "/FI", "IMAGENAME eq rustc.exe"], capture_output=True, text=True, errors="ignore")
    r2 = subprocess.run(["tasklist", "/FI", "IMAGENAME eq cargo.exe"], capture_output=True, text=True, errors="ignore")
    return "rustc.exe" in r.stdout or "cargo.exe" in r2.stdout


def run_one(arm, cell, w, seed):
    p = subprocess.run([str(BIN), "run", arm, cell, str(w), str(seed)], capture_output=True, text=True, timeout=180)
    if p.returncode != 0:
        raise RuntimeError(f"bench failed rc={p.returncode}: {arm} {cell}\n{p.stderr[-1500:]}")
    line = p.stdout.strip().splitlines()[-1]
    d = json.loads(line)
    assert d["arm"] == arm and d["cell"] == cell
    return d


def main():
    rng = random.Random(20261228)
    smoke = len(sys.argv) > 1 and sys.argv[1] == "--smoke"
    blocks_target = 1 if smoke else BLOCKS
    suffix = "smoke" if smoke else (sys.argv[1] if len(sys.argv) > 1 else "formal")
    csv_path = OUT / f"{suffix}.jsonl"

    with open(csv_path, "w", encoding="utf-8", newline="\n") as f:
        for cell, w in CELLS:
            base_order = ARMS[:]
            rng.shuffle(base_order)
            all_orders = []
            for _ in range(4):
                for r in range(5):
                    all_orders.append([base_order[(r + c) % 5] for c in range(5)])

            clean_blocks = 0
            attempt = 0
            max_attempts = blocks_target * 4 + 20
            while clean_blocks < blocks_target and attempt < max_attempts:
                order = all_orders[clean_blocks % len(all_orders)]
                attempt += 1
                dirty_pre = foreign_compilers_present()
                batch_rows = []
                seed_base = rng.randint(1, 1 << 30)
                ok = True
                for pos, arm in enumerate(order):
                    try:
                        d = run_one(arm, cell, w, seed_base + pos * 977)
                    except Exception as e:
                        print(f"[{cell}] ERROR: {e}", flush=True)
                        ok = False
                        break
                    batch_rows.append((pos, d))
                dirty_post = foreign_compilers_present()
                if not ok or dirty_pre or dirty_post:
                    print(f"[{cell}] dirty block dropped (pre={dirty_pre} post={dirty_post} ok={ok})", flush=True)
                    time.sleep(1)
                    continue
                b_idx = clean_blocks
                for pos, d in batch_rows:
                    rec = {"block": b_idx, "pos": pos, **d}
                    f.write(json.dumps(rec) + "\n")
                f.flush()
                clean_blocks += 1
                adp = next((r[1] for r in batch_rows if r[1]["arm"] == "ADPB"), {})
                tps = {r[1]["arm"]: round(r[1]["tp"] / 1e6, 3) for r in batch_rows}
                print(f"[{cell}] block {clean_blocks}/{blocks_target} tp(M/s)={tps} adpb_q_end={adp.get('q_limit_end')}", flush=True)
            status = "OK" if clean_blocks == blocks_target else ("PARTIAL" if clean_blocks >= min(10, blocks_target) else "INCONCLUSIVE")
            f.write(json.dumps({"status_rec": True, "cell": cell, "clean_blocks": clean_blocks, "attempts": attempt, "status": status}) + "\n")
            f.flush()
            print(f"[{cell}] DONE status={status} clean_blocks={clean_blocks} attempts={attempt}", flush=True)


if __name__ == "__main__":
    main()
