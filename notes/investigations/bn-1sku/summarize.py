"""Batch times include 256 calls. Compare paired ratios within each load state."""
from csv import DictReader
from pathlib import Path
from statistics import median
import sys


candidate = len(sys.argv) > 1
cases = ["lf", "pipe", "crlf", "unicode"]
if candidate:
    cases.extend(["prefix", "long"])
name = sys.argv[1].removeprefix("--") + ".tsv" if candidate else "batches.tsv"
with Path(__file__).with_name(name).open() as f:
    rows = list(DictReader(f, delimiter="\t"))
assert len(rows) == 3 * 4 * 20 * len(cases) * 4
print("cpu load case old_ns new_ns split_ns matched_ns old/new wins scheduled_old/new split/matched new/matched".replace(" ", "\t"))
for cpu in ("7", "9", "10"):
    for load in ("0", "1"):
        for case in cases:
            group = [r for r in rows if (r["cpu"], r["load"], r["case"]) == (cpu, load, case)]
            paths = ["old", "new", "split", "matched"]
            batches = {(r["block"],r["round"],r["path"]):r for r in group}
            keys = sorted({k[:2] for k in batches})
            assert len(keys) == 40 and len(batches) == 160

            def times(path, field="wall_ns"):
                return [int(batches[b,i,path][field]) for b,i in keys]

            def ratio(a,b,field="wall_ns"):
                return round(median(x/y for x,y in zip(times(a,field),times(b,field))), 3)

            print(cpu,load,case,*(round(median(times(p))/256) for p in paths),
                  ratio("old","new"),sum(a>b for a,b in zip(times("old"),times("new"))),
                  ratio("old","new","scheduled_ns"),ratio("split","matched"),
                  ratio("new","matched"),sep="\t")
