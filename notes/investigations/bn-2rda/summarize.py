"""Recompute full-call medians and paired wins from the six frozen runs."""
from csv import DictReader
from pathlib import Path
from statistics import median

data = {}
for version in ("before", "after"):
    for suffix in ("", "2", "3"):
        with Path(__file__).with_name(f"{version}{suffix}.tsv").open() as f:
            for row in DictReader(f, delimiter="\t"):
                key = row["entry"], row["case"]
                group = data.setdefault(key, {})
                group.setdefault((version, row["path"]), []).append(row)

assert len(data) == 12
print("entry\tcase\tbefore_ns\tafter_ns\tspeedup\twins\trust_ns\tbytes_saved")
for key, group in data.items():
    assert len(group) == 6
    assert all(len(records) == 3 for records in group.values())
    old, new = [group[v, "planned"] for v in ("before", "after")]
    a, b, rust = [
        [int(r["median_ns"]) for r in rows] for rows in (old, new, group["after", "rust"])
    ]
    saved = {int(x["bytes"]) - int(y["bytes"]) for x, y in zip(old, new)}
    assert len(saved) == 1
    print(*key, median(a), median(b), round(median(a) / median(b), 3),
          sum(x > y for x, y in zip(a, b)), median(rust), saved.pop(), sep="\t")
