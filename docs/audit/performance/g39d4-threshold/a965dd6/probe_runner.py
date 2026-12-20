"""#334 probe 运行器（prereg §5/§7-G4：alloc/bytes/peak + build/scan 分段 + 正确性）。

- 覆盖：全部门禁臂 dense 组合 + 训练角落 + G5 组合×workload。
- 断言（G4）：linear allocs==0；hybrid routed-linear allocs==linear；
  hybrid routed-set allocs==set allocs∈{1,2} 且 bytes 差 ≤25%；
  三臂 unknown/resync/fnv 逐臂全等；hybrid.routed == 预期路由。
"""
import json
import os
import subprocess
import sys
from pathlib import Path

RUN = Path(__file__).resolve().parent
EXE = RUN / "bench" / "target" / "release" / "gh334_bench.exe"

WL_ALL = ["dense", "first", "tail", "miss", "sparse", "hostile", "dup1"]
WL_G5B = ["dense", "first", "dup1"]
TRAIN_CORNERS = [("n50k", "d1k"), ("n50k", "d4096"), ("n10k", "d4096"),
                 ("n256", "d4096"), ("n16", "d4096"), ("n256", "d32")]


def probe(n, d, w, arm, t, reps=9):
    p = subprocess.run(
        [str(EXE), "probe", n, d, w, arm, str(reps)],
        capture_output=True, text=True, cwd=str(RUN / "bench"),
        env={**os.environ, "GH334_T": str(t)},
    )
    if p.returncode != 0:
        raise RuntimeError(f"probe failed: {p.stderr}")
    return json.loads(p.stdout.strip().splitlines()[-1])


def main() -> int:
    freeze = json.loads((RUN / "freeze.json").read_text(encoding="utf-8"))
    if not freeze["shape_ok"]:
        print("NO candidate — probes not required (prereg §6.3)")
        return 0
    plan = json.loads((RUN / "gates" / "arm_plan.json").read_text(encoding="utf-8"))
    t = freeze["T"]

    dense_combos = {tuple(x) for x in (plan["arms"]["g1"] + plan["arms"]["g2a"]
                                       + plan["arms"]["g2b"] + plan["arms"]["g5a"])}
    g5a = {tuple(x) for x in plan["arms"]["g5a"]}
    g5b = {tuple(x) for x in plan["arms"]["g5b"]}

    out, asserts = {}, []
    ok_all = True

    def check(cond, msg):
        nonlocal ok_all
        asserts.append({"pass": bool(cond), "msg": msg})
        if not cond:
            ok_all = False

    for (n, d) in sorted(dense_combos | g5b | set(TRAIN_CORNERS)):
        rows = {a: probe(n, d, "dense", a, t) for a in ("linear", "set", "hybrid")}
        lin, st, hy = rows["linear"], rows["set"], rows["hybrid"]
        routed = (N_V[n] * D_V[d]) >= t
        check(lin["allocs"] == 0, f"{n}_{d} dense linear allocs==0 (got {lin['allocs']})")
        check(hy["routed"] == routed,
              f"{n}_{d} dense hybrid routed=={routed} (got {hy['routed']})")
        check(lin["decisions_fnv"] == st["decisions_fnv"] == hy["decisions_fnv"]
              and lin["unknown_tags_skipped"] == st["unknown_tags_skipped"] == hy["unknown_tags_skipped"]
              and lin["needs_resync"] == st["needs_resync"] == hy["needs_resync"],
              f"{n}_{d} dense semantic outputs identical across arms")
        if routed:
            check(hy["allocs"] == st["allocs"] and hy["allocs"] in (1, 2),
                  f"{n}_{d} dense hybrid routed allocs==set allocs∈{{1,2}} "
                  f"(hy={hy['allocs']} set={st['allocs']})")
            if st["bytes"]:
                check(abs(hy["bytes"] - st["bytes"]) <= 0.25 * st["bytes"],
                      f"{n}_{d} dense hybrid bytes within 25% of set "
                      f"(hy={hy['bytes']} set={st['bytes']})")
        else:
            check(hy["allocs"] == lin["allocs"],
                  f"{n}_{d} dense hybrid unrouted allocs==linear "
                  f"(hy={hy['allocs']} lin={lin['allocs']})")
        out[f"{n}_{d}_dense"] = rows

    for (n, d) in sorted(g5a):
        for w in WL_ALL:
            rows = {a: probe(n, d, w, a, t) for a in ("linear", "hybrid")}
            check(rows["linear"]["decisions_fnv"] == rows["hybrid"]["decisions_fnv"]
                  and rows["linear"]["unknown_tags_skipped"] == rows["hybrid"]["unknown_tags_skipped"]
                  and rows["linear"]["needs_resync"] == rows["hybrid"]["needs_resync"],
                  f"{n}_{d} {w} semantic outputs identical (linear vs hybrid)")
            out[f"{n}_{d}_{w}"] = rows
    for (n, d) in sorted(g5b - dense_combos):
        for w in WL_G5B:
            rows = {a: probe(n, d, w, a, t) for a in ("linear", "hybrid")}
            check(rows["linear"]["decisions_fnv"] == rows["hybrid"]["decisions_fnv"],
                  f"{n}_{d} {w} fnv identical")
            out[f"{n}_{d}_{w}"] = rows

    (RUN / "probes.json").write_text(json.dumps({
        "T": t, "rows": out, "asserts": asserts, "all_pass": ok_all,
    }, indent=1), encoding="utf-8")
    print(f"probes: {len(out)} combo-workloads, asserts: "
          f"{sum(1 for a in asserts if a['pass'])}/{len(asserts)} pass")
    for a in asserts:
        if not a["pass"]:
            print(f"  ASSERT FAIL: {a['msg']}")
    print(f"G4 {'PASS' if ok_all else 'FAIL'}")
    return 0


N_V = {"n1": 1, "n16": 16, "n256": 256, "n1k": 1000, "n10k": 10000,
       "n50k": 50000, "n65536": 65536}
D_V = {f"d{k}": k for k in (1, 2, 4, 8, 16, 32, 64, 256, 1000, 4096)}

if __name__ == "__main__":
    sys.exit(main())
