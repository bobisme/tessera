#!/usr/bin/env python3
"""Validate the versioned CPU acceptance inventory and existing fixture links."""
import argparse
import json
from pathlib import Path
import re
import tempfile

from native_first_failure_oracle import invoke, stock_fields

ROOT = Path(__file__).resolve().parents[1]
if not __debug__:
    raise SystemExit("assertions required")
inventory = json.loads((ROOT / "tests/native_acceptance_inventory.json").read_text())
assert inventory["version"] == 1
ids = set()
for row in inventory["rows"]:
    assert row["id"] not in ids, row["id"]
    ids.add(row["id"])
    assert (ROOT / row["source"]).is_file(), row
    assert row["parity"] in ("required", "excluded"), row
    assert re.fullmatch(r"bn-[a-z0-9]+", row["owner"]), row
    assert row["expected"] and row["boundary"] and "input" in row, row
assert any(r["parity"] == "excluded" for r in inventory["rows"])
print(f"inventory v{inventory['version']}: {len(ids)} rows, source links valid")

parser = argparse.ArgumentParser()
parser.add_argument("--execute", action="store_true",
                    help="build and run each executable row on interpreter and stock CPU")
args = parser.parse_args()
if args.execute:
    tess = ROOT / "target/debug/tessera"
    if not tess.is_file():
        raise SystemExit("first run cargo build --bin tessera")
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as temp:
        for row in inventory["rows"]:
            if row["expected"] in ("out-of-scope", "deployment-test"):
                continue
            binary = Path(temp) / row["id"]
            build = invoke([tess, "build", "--backend", "rust", row["source"], "-o", binary])
            if "stock_build_reject" in row:
                assert build["status"] == 1 and row["stock_build_reject"] in build["stderr"], (row["id"], build)
                dims = ["--dims", row["dims"]] if "dims" in row else []
                result = stock_fields(invoke([tess, "run", row["source"], "-", *dims, "--json"], row["input"]))
                assert result["class"] == row["expected"], (row["id"], result)
                print(f"{row['id']}: documented stock build rejection; interpreter {row['expected']}")
                continue
            if build["status"]:
                raise AssertionError((row["id"], "build", build))
            dims = ["--dims", row["dims"]] if "dims" in row else []
            interpreter = invoke([tess, "run", row["source"], "-", *dims, "--json"], row["input"])
            native = invoke([binary, *dims, "--json"], row["input"])
            a, b = stock_fields(interpreter), stock_fields(native)
            if a != b:
                raise AssertionError((row["id"], a, b))
            if row["expected"] == "success":
                assert a["status"] == 0, (row["id"], a)
            else:
                assert a["class"] == row["expected"], (row["id"], a)
            print(f"{row['id']}: interpreter and stock CPU agree: {row['expected']}")
