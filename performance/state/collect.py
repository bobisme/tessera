"""Combine one exam output directory into a TSV; keep missing rows explicit."""

import csv
import pathlib
import sys

root = pathlib.Path(sys.argv[1])
writer = csv.writer(sys.stdout, delimiter="\t", lineterminator="\n")
writer.writerow(
    [
        "task",
        "arm",
        "lanes",
        "cost",
        "trials",
        "search_ns",
        "check",
        "ns",
        "proof",
        "ms",
        "readout",
    ]
)


def rows(path):
    if not path.exists():
        return {}
    with path.open() as stream:
        return {r["arm"]: r for r in csv.DictReader(stream, delimiter="\t")}


for name in ("a1", "a2", "a3", "b1", "b2", "b3"):
    folder = root / name
    tables = [rows(folder / f"{s}.tsv") for s in ("prepare", "measure", "lean")]
    for arm in ("rust", "existing", "cold", "warm", "long"):
        data = {}
        for table in tables:
            data.update(table.get(arm, {}))
        plan = folder / f"{arm}.txt"
        expr = plan.read_text().splitlines()[-1] if plan.exists() else "-"
        keys = ["lanes", "cost", "trials", "search_ns", "check", "ns", "proof", "ms"]
        writer.writerow([name, arm, *(data.get(k, "-") for k in keys), expr])
