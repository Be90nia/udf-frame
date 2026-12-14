#!/usr/bin/env python3
"""Create a Markdown index from cargo-mutants raw output directories.

Layout: cargo-mutants --output <artifacts>/<target> writes its `mutants.out`
directory INSIDE that path, so the raw evidence lives at
<artifacts>/<target>/mutants.out/{mutants.json, outcomes.json, caught.txt,
missed.txt, timeout.txt, unviable.txt, diffs/, logs/}. This script never
rewrites those raw files; it only adds SUMMARY.md beside them.

Completeness gate (#275 B.5/B.6):
- A target with zero generated mutants is incomplete: no mutation evidence,
  never a success.
- mutants.json, outcomes.json and the per-outcome text lists must reconcile
  in both count and identity; any gap or unknown identity fails the run.
- Only `caught` counts as killed. missed/timeout/unviable/success/failure are
  reported separately and never folded into killed.
"""
from pathlib import Path
import json
import sys

LIST_FILES = ("caught.txt", "missed.txt", "timeout.txt", "unviable.txt")


def canonical_outcome(summary: str) -> str:
    """Normalize a cargo-mutants summary string to a canonical class."""
    text = summary.strip().lower().replace("-", "_")
    if text in ("caught_mutant", "caught", "caughtmutant"):
        return "caught"
    if text in ("missed_mutant", "missed", "missedmutant"):
        return "missed"
    if text == "timeout":
        return "timeout"
    if text == "unviable":
        return "unviable"
    return text  # success / failure stay distinct and are never counted as killed


def load_json(path: Path):
    return json.loads(path.read_text(encoding="utf-8"))


def mutant_name(scenario) -> str | None:
    """Extract the mutant name from an outcomes.json scenario entry."""
    if isinstance(scenario, dict) and "Mutant" in scenario:
        payload = scenario["Mutant"]
        if isinstance(payload, dict) and "name" in payload:
            return payload["name"]
    return None


def read_list(path: Path) -> set[str]:
    return {line.strip() for line in path.read_text(encoding="utf-8").splitlines() if line.strip()}


def audit_target(directory: Path) -> tuple[str, list[str]]:
    """Return (table row, detail lines). An empty detail list means complete."""
    details: list[str] = []
    out_dir = directory / "mutants.out"
    mutants_path = out_dir / "mutants.json"
    outcomes_path = out_dir / "outcomes.json"

    if not mutants_path.exists() or not outcomes_path.exists():
        missing = [n for n, p in (("mutants.json", mutants_path), ("outcomes.json", outcomes_path)) if not p.exists()]
        details.append(
            f"missing raw evidence under {out_dir}: {', '.join(missing)} — "
            "either cargo-mutants never ran here or generated zero mutants"
        )
        return f"| {directory.name} | 0 | 0 | 0 | 0 | 0 | incomplete |", details

    mutants = load_json(mutants_path)
    outcomes = load_json(outcomes_path)
    if isinstance(outcomes, dict):
        outcomes = outcomes.get("outcomes", [])
    if not isinstance(mutants, list) or not isinstance(outcomes, list):
        details.append("malformed mutants.json/outcomes.json (not JSON lists)")
        return f"| {directory.name} | ? | ? | ? | ? | ? | incomplete |", details

    generated = {entry["name"]: entry for entry in mutants if isinstance(entry, dict) and "name" in entry}

    if not generated:
        details.append("mutants.json lists zero mutants — no mutation evidence; run is incomplete")
        return f"| {directory.name} | 0 | 0 | 0 | 0 | 0 | incomplete |", details

    # outcomes.json side: one outcome per mutant, no unknown identities.
    from_outcomes: dict[str, str] = {}
    for entry in outcomes:
        name = mutant_name(entry.get("scenario") if isinstance(entry, dict) else None)
        if name is None:
            continue  # baseline scenario (unmutated control) — not a mutant outcome
        summary = canonical_outcome(str(entry.get("summary", "")))
        if name in from_outcomes:
            details.append(f"outcomes.json has duplicate outcomes for mutant {name}")
        from_outcomes[name] = summary

    unknown = sorted(set(from_outcomes) - set(generated))
    if unknown:
        details.append(f"outcomes.json references mutants absent from mutants.json: {', '.join(unknown)}")
    missing = sorted(set(generated) - set(from_outcomes))
    if missing:
        details.append(
            f"{len(missing)} mutants have no outcome in outcomes.json (run interrupted?): "
            + "; ".join(missing[:5])
            + (" …" if len(missing) > 5 else "")
        )

    # Outcome lists side: identity reconciliation with the JSON verdicts.
    from_lists: dict[str, set[str]] = {}
    for filename in LIST_FILES:
        path = out_dir / filename
        if path.exists():
            from_lists[canonical_outcome(filename.removesuffix(".txt"))] = read_list(path)

    for outcome_class, names in sorted(from_lists.items()):
        json_side = {n for n, s in from_outcomes.items() if s == outcome_class}
        if names != json_side:
            only_list = sorted(names - json_side)
            only_json = sorted(json_side - names)
            if only_list:
                details.append(f"{outcome_class}.txt lists mutants not classified {outcome_class} in outcomes.json: {', '.join(only_list[:5])}")
            if only_json:
                details.append(f"outcomes.json classifies {outcome_class} mutants missing from {outcome_class}.txt: {', '.join(only_json[:5])}")

    counts = {key: 0 for key in ("caught", "missed", "timeout", "unviable")}
    other = 0
    for summary in from_outcomes.values():
        if summary in counts:
            counts[summary] += 1
        else:
            other += 1
    if other:
        details.append(f"{other} mutants carry non-terminal outcomes (success/failure) — unexplained, run incomplete")

    unexplained = counts["missed"] + counts["timeout"] + counts["unviable"] + other
    if unexplained:
        survivors = sorted(
            ((n, s) for n, s in from_outcomes.items() if s != "caught"), key=lambda x: x[1]
        )
        named = "; ".join(f"{s}: {n}" for n, s in survivors[:5])
        details.append(
            f"{unexplained} mutant(s) not killed (missed/timeout/unviable/other) — gate blocked: {named}"
            + (" …" if len(survivors) > 5 else "")
        )
    if missing or unknown or unexplained or details:
        status = "incomplete"
    else:
        status = "complete"
    row = (
        f"| {directory.name} | {len(generated)} | {counts['caught']} | {counts['missed']} | "
        f"{counts['timeout']} | {counts['unviable']} | {status} |"
    )
    return row, details


def main() -> int:
    root = Path(sys.argv[1] if len(sys.argv) > 1 else "mutation-artifacts")
    lines = [
        "# Mutation audit summary",
        "",
        "Generated from cargo-mutants raw output (mutants.out inside each target directory).",
        "JSON, diffs and per-mutant logs are retained beside this file and never rewritten.",
        "",
        "| Target | Generated | Killed | Missed | Timeout | Unviable | Status |",
        "|---|---:|---:|---:|---:|---:|---|",
    ]
    incomplete = False
    found = False

    target_dirs = sorted(p for p in root.iterdir() if p.is_dir()) if root.exists() else []
    for directory in target_dirs:
        found = True
        row, details = audit_target(directory)
        lines.append(row)
        for detail in details:
            lines.append(f"")
            lines.append(f"**{directory.name}: {detail}**")
            incomplete = True

    if not found:
        lines.append("| (no output) | 0 | 0 | 0 | 0 | 0 | incomplete |")
        lines.append("")
        lines.append("**no target directories found under the artifacts root; run is incomplete.**")
        incomplete = True

    lines += [
        "",
        "## Interpretation",
        "",
        "- Killed = caught, and only caught. missed, timeout, unviable, zero-mutant targets",
        "  and any reconciliation gap are never counted as killed.",
        "- A target with zero generated mutants is an incomplete run, not a zero-survivor success.",
        "- Every claimed kill must be tied to the exact mutant name, source span/diff, package,",
        "  feature set, test command, commit SHA and workflow run recorded in the raw artifacts.",
        "- A mutant that cargo-mutants cannot generate is not automatically equivalent or",
        "  unreachable; such claims need a separate documented proof and reviewer approval.",
        "",
    ]
    root.mkdir(parents=True, exist_ok=True)
    report = root / "SUMMARY.md"
    report.write_text("\n".join(lines), encoding="utf-8")
    print(report.read_text(encoding="utf-8"))
    if incomplete:
        raise SystemExit("mutation audit incomplete: unexplained missed/timeout/unviable, zero-mutant target, or broken three-way reconciliation")


if __name__ == "__main__":
    main()
