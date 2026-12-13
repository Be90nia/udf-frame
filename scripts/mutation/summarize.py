#!/usr/bin/env python3
"""Create a Markdown index from cargo-mutants raw output directories.

The original mutants.json, outcomes.json, diffs and logs remain untouched.
Any missed, timed-out or unviable mutant fails the targeted gate until reviewed.
"""
from pathlib import Path
import sys

root = Path(sys.argv[1] if len(sys.argv) > 1 else ".mutation-artifacts")
lines = [
    "# Mutation audit summary",
    "",
    "Generated from cargo-mutants raw output. JSON, diffs and per-mutant logs are retained beside this file.",
    "",
    "| Target | Mutants | Killed | Survived | Timeout | Unviable |",
    "|---|---:|---:|---:|---:|---:|",
]
incomplete = False
found = False

for directory in sorted(p for p in root.iterdir() if p.is_dir()) if root.exists() else []:
    found = True
    counts = {}
    for outcome in ("caught", "missed", "timeout", "unviable"):
        path = directory / f"{outcome}.txt"
        counts[outcome] = sum(1 for line in path.read_text().splitlines() if line.strip()) if path.exists() else 0
    total = sum(counts.values())
    lines.append(
        f"| {directory.name} | {total} | {counts['caught']} | {counts['missed']} | "
        f"{counts['timeout']} | {counts['unviable']} |"
    )
    if counts["missed"] or counts["timeout"] or counts["unviable"]:
        incomplete = True
    if not (directory / "mutants.json").exists() or not (directory / "outcomes.json").exists():
        incomplete = True
        lines.append(f"\n**{directory.name}: missing mutants.json or outcomes.json; run is incomplete.**\n")

if not found:
    lines.append("| (no output) | 0 | 0 | 0 | 0 | 0 |")
    incomplete = True

lines += [
    "",
    "## Interpretation",
    "",
    "- caught means the selected test suite detected the mutant.",
    "- missed, timeout, and unviable are not counted as killed.",
    "- Missing raw JSON is an incomplete run, not a zero-mutant success.",
    "- Review each mutant's stable identity, source span, diff, log, package, feature set and CI commit before accepting it as evidence.",
    "",
]
root.mkdir(parents=True, exist_ok=True)
report = root / "SUMMARY.md"
report.write_text("\n".join(lines), encoding="utf-8")
print(report.read_text(encoding="utf-8"))
if incomplete:
    raise SystemExit("mutation audit incomplete: survived, timed out, unviable, or missing raw evidence")
