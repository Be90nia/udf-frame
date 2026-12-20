"""#334 documentary probes（非门禁证据：边界形状 + workload 敏感面 + alloc/peak）。

7 组合 × 7 workload × 3 臂；hybrid 用冻结 T=200001 路由。正确性三臂全等断言。
"""
import json
import os
import subprocess
import sys
from pathlib import Path

RUN = Path(__file__).resolve().parent
EXE = RUN / "bench" / "target" / "release" / "gh334_bench.exe"

COMBOS = [("n10k", "d4096"), ("n50k", "d4"), ("n256", "d256"),
          ("n16", "d4096"), ("n1k", "d32"), ("n50k", "d4096"), ("n10k", "d1")]
WORKLOADS = ["dense", "first", "tail", "miss", "sparse", "hostile", "dup1"]
T = 200001


def probe(n, d, w, arm, reps=9):
    p = subprocess.run(
        [str(EXE), "probe", n, d, w, arm, str(reps)],
        capture_output=True, text=True, cwd=str(RUN / "bench"),
        env={**os.environ, "GH334_T": str(T)},
    )
    if p.returncode != 0:
        raise RuntimeError(f"probe failed {n} {d} {w} {arm}: {p.stderr}")
    return json.loads(p.stdout.strip().splitlines()[-1])


def main() -> int:
    out, bad = {}, []
    for (n, d) in COMBOS:
        for w in WORKLOADS:
            rows = {a: probe(n, d, w, a) for a in ("linear", "set", "hybrid")}
            key = f"{n}_{d}_{w}"
            out[key] = rows
            fnv = {rows[a]["decisions_fnv"] for a in rows}
            unk = {rows[a]["unknown_tags_skipped"] for a in rows}
            rsy = {rows[a]["needs_resync"] for a in rows}
            if len(fnv) != 1 or len(unk) != 1 or len(rsy) != 1:
                bad.append(key)
            lin_med = rows["linear"]["t_build_ns"] + rows["linear"]["t_scan_ns"]
            set_med = rows["set"]["t_build_ns"] + rows["set"]["t_scan_ns"]
            print(f"{key:22s} lin={lin_med/1e3:9.2f}us set={set_med/1e3:9.2f}us "
                  f"ratio={set_med/lin_med:8.4f} "
                  f"set_build={rows['set']['t_build_ns']/1e3:8.2f}us "
                  f"set_alloc={rows['set']['allocs']} peak={rows['set']['peak']}",
                  flush=True)
    (RUN / "probes_doc.json").write_text(
        json.dumps({"T": T, "rows": out, "semantic_mismatch": bad}, indent=1),
        encoding="utf-8")
    print(f"\nsemantic mismatches: {bad if bad else 'NONE (all arms identical)'}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
