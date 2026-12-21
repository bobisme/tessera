#!/usr/bin/env python3
"""Validate or run selected existing CPU suites; fail if a filter runs no tests."""
import argparse
import json
from pathlib import Path
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]
if not __debug__:
    raise SystemExit("assertions required")
data = json.loads((ROOT / "tests/native_cpu_suite_manifest.json").read_text())
assert data["version"] == 1
rows = {row["id"]: row for row in data["rows"]}
assert len(rows) == len(data["rows"])
for row in rows.values():
    assert (ROOT / row["source"]).is_file(), row
    suite = ROOT / "tests" / (row["suite"] + ".rs")
    assert suite.is_file(), row
    assert re.search(r"\bfn\s+" + re.escape(row["test"]) + r"\s*\(", suite.read_text()), row
    assert row["parity"] in ("required", "excluded")
    assert row["expected"] in ("pass", "excluded")
    assert re.fullmatch(r"bn-[a-z0-9]+", row["owner"]), row

parser = argparse.ArgumentParser()
parser.add_argument("--run", action="append", default=[], metavar="ID",
                    help="run a required row; repeat or specify all")
args = parser.parse_args()
selected = list(rows) if "all" in args.run else args.run
for name in selected:
    if name not in rows:
        parser.error(f"unknown row {name}")
    row = rows[name]
    if row["parity"] == "excluded":
        if "all" not in args.run:
            parser.error(f"{name} is excluded from the CPU gate")
        continue
    features = ["--features", ",".join(row["features"])] if row.get("features") else []
    cmd = ["cargo", "test", "--locked", "--no-default-features", *features, "--test", row["suite"],
           row["test"], "--", "--exact"]
    result = subprocess.run(cmd, cwd=ROOT, text=True, capture_output=True, timeout=1800)
    matches = re.findall(r"test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored", result.stdout)
    if result.returncode or not matches or any(int(p) < 1 or int(f) or int(i) for p, f, i in matches):
        raise SystemExit(f"{name} failed or ran no tests:\n{result.stdout}\n{result.stderr}")
    print(f"{name}: passed ({matches[-1][0]} test)")
print(f"manifest v{data['version']}: {len(rows)} rows validated, {len(selected)} selected")
