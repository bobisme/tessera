"""Median of five process medians, paired wins and allocation calls."""
from csv import DictReader
from pathlib import Path
from statistics import median
import sys

directory = Path(__file__).parent
if len(sys.argv) > 1:
    directory /= sys.argv[1]


def read(version):
    runs = []
    for suffix in ("", "2", "3", "4", "5"):
        with (directory / f"{version}{suffix}.tsv").open() as f:
            rows = {(r["entry"], r["case"], r["path"]): r for r in DictReader(f, delimiter="\t")}
        assert len(rows) == 66
        runs.append(rows)
    return runs


before, after = read("before"), read("after")
print("entry\tcase\tbefore_ns\tafter_ns\tspeedup\twins\trust_ns\told_calls\tnew_calls")
for entry, case, path in before[0]:
    if path != "planned":
        continue
    old, new, rust = [
        [int(run[entry, case, p]["median_ns"]) for run in group]
        for group, p in [(before, path), (after, path), (after, "rust")]
    ]
    calls = [median(int(run[entry, case, path]["calls"]) for run in group)
             for group in (before, after)]
    print(entry, case, median(old), median(new), round(median(old) / median(new), 3),
          sum(x > y for x, y in zip(old, new)), median(rust), *calls, sep="\t")
