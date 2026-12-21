"""Summarize bench.py TSV from stdin. Durations except kernel are ms."""
import csv
from statistics import median
import sys

groups = {}
for row in csv.DictReader(sys.stdin,delimiter="\t"):
    group = groups.setdefault((row["program"],row["mode"]),{})
    sample = int(row["sample"])
    if sample in group:
        raise ValueError("duplicate sample")
    group[sample] = row

if len(groups)!=27:
    raise ValueError("expected nine programs and three backends")
print("program mode build_ms build_MiB frontend_ms lower_ms emit_ms link_ms bytes process_ms run_MiB kernel_us")
for (name,mode),group in groups.items():
    if sorted(group)!=[1,2,3,4,5]:
        raise ValueError("incomplete sample")
    def mid(key,unit=1e6):
        values=[r[key] for r in group.values()]
        if all(v=="-" for v in values):
            return "-"
        return f"{median(map(float,values))/unit:.4f}"
    print(name,mode,mid("build"),mid("build_kib",1024),mid("frontend"),
          mid("lower"),mid("emit"),mid("link"),int(float(mid("bytes",1))),
          mid("process"),mid("run_kib",1024),mid("kernel",1000))
