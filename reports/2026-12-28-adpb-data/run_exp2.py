"""实验 2 采数驱动（复用 run_ab.py 结构，指向 exp2_bench.exe 与 4 格）。"""
import json, random, subprocess, sys, time
from pathlib import Path

BASE = Path(__file__).resolve().parent
BIN = BASE / "target-ab-exp2-v5" / "release" / "exp2_bench.exe"
OUT = BASE / "results"
OUT.mkdir(parents=True, exist_ok=True)
CELLS = [("ws_c0_w16", 16), ("ws_skew_w16", 16), ("ws_pulse_w16", 16), ("ws_c0_w4", 4)]
ARMS = ["Q4", "Q16", "Q64", "SFIFO", "ADPB"]


def foreign_compilers_present():
    r = subprocess.run(["tasklist", "/FI", "IMAGENAME eq rustc.exe"], capture_output=True, text=True, errors="ignore")
    r2 = subprocess.run(["tasklist", "/FI", "IMAGENAME eq cargo.exe"], capture_output=True, text=True, errors="ignore")
    return "rustc.exe" in r.stdout or "cargo.exe" in r2.stdout


def run_one(arm, cell, w, seed):
    p = subprocess.run([str(BIN), "run", arm, cell, str(w), str(seed)], capture_output=True, text=True, timeout=180)
    if p.returncode != 0:
        raise RuntimeError(f"rc={p.returncode}: {arm} {cell}\n{p.stderr[-1200:]}")
    d = json.loads(p.stdout.strip().splitlines()[-1])
    assert d["arm"] == arm and d["cell"] == cell
    return d


def main():
    rng = random.Random(20261229)
    smoke = len(sys.argv) > 1 and sys.argv[1] == "--smoke"
    blocks_target = 1 if smoke else 20
    suffix = "exp2_smoke" if smoke else "exp2_formal"
    with open(OUT / f"{suffix}.jsonl", "w", encoding="utf-8", newline="\n") as f:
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
                batch = []
                ok = True
                seed_base = rng.randint(1, 1 << 30)
                for pos, arm in enumerate(order):
                    try:
                        batch.append((pos, run_one(arm, cell, w, seed_base + pos * 977)))
                    except Exception as e:
                        print(f"[{cell}] ERR: {e}", flush=True)
                        ok = False
                        break
                dirty_post = foreign_compilers_present()
                if not ok or dirty_pre or dirty_post:
                    print(f"[{cell}] dirty dropped (pre={dirty_pre} post={dirty_post} ok={ok})", flush=True)
                    time.sleep(1)
                    continue
                b = clean_blocks
                for pos, d in batch:
                    f.write(json.dumps({"block": b, "pos": pos, **d}) + "\n")
                f.flush()
                clean_blocks += 1
                tps = {r[1]["arm"]: round(r[1]["tp"] / 1e6, 3) for r in batch}
                adp = next(r[1] for r in batch if r[1]["arm"] == "ADPB")
                print(f"[{cell}] block {clean_blocks}/{blocks_target} tp={tps} q_end={adp.get('q_limit_end')}", flush=True)
            status = "OK" if clean_blocks == blocks_target else ("PARTIAL" if clean_blocks >= min(10, blocks_target) else "INCONCLUSIVE")
            f.write(json.dumps({"status_rec": True, "cell": cell, "clean_blocks": clean_blocks, "attempts": attempt, "status": status}) + "\n")
            f.flush()
            print(f"[{cell}] DONE {status} {clean_blocks}", flush=True)


if __name__ == "__main__":
    main()
