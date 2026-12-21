"""Recover the original CPU 7 dense literal measurements and Rust controls."""
from csv import DictReader
from pathlib import Path
from statistics import median

root = Path(__file__).parents[1] / "bn-uj0c" / "final7"
print("pair\told_ns\tnew_ns\told_rust_ns\tnew_rust_ns\told_over_rust\tnew_over_rust")
pairs = []
for i, suffix in enumerate(["", "2", "3", "4", "5"], 1):
    data = {}
    for version in ("before", "after"):
        with (root / f"{version}{suffix}.tsv").open() as f:
            data[version] = {r["path"]: int(r["median_ns"]) for r in DictReader(f, delimiter="\t")
                             if r["entry"] == "literal-count" and r["case"] == "dense"}
    old, new, a, b = [data[v][p] for p in ("planned", "rust") for v in ("before", "after")]
    pairs.append((old, new, a, b, round(old/a, 3), round(new/b, 3)))
    print(i, *pairs[-1], sep="\t")
print("median", *map(median, zip(*pairs)), sep="\t")
