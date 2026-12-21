"""Compare full-call time and allocation across three process pairs."""
from csv import DictReader
from pathlib import Path
from statistics import median


def read(version):
    runs = []
    for suffix in ("", "2", "3"):
        with Path(__file__).with_name(f"{version}{suffix}.tsv").open() as f:
            rows = {(r["case"], r["path"]): r for r in DictReader(f, delimiter="\t")}
        assert len(rows) == 18
        runs.append(rows)
    return runs


before, after = read("before"), read("after")
print("case\tbefore_ns\tafter_ns\tspeedup\twins\trust_ns\told_calls\tnew_calls\tbytes_saved")
for case, path in before[0]:
    if path != "planned":
        continue
    old, new, rust = [
        [int(run[case, p]["median_ns"]) for run in group]
        for group, p in [(before, path), (after, path), (after, "rust")]
    ]
    allocations = {
        (a["calls"], b["calls"], int(a["bytes"]) - int(b["bytes"]))
        for x, y in zip(before, after)
        for a, b in [(x[case, path], y[case, path])]
    }
    assert len(allocations) == 1
    print(case, median(old), median(new), round(median(old) / median(new), 3),
          sum(x > y for x, y in zip(old, new)), median(rust), *allocations.pop(), sep="\t")
