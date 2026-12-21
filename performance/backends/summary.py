"""Summarize a complete run; never drop failed or missing measurements."""
from collections import defaultdict
import csv
from statistics import median
import sys
from run import ENGINES, ROUNDS, SOURCES

groups = defaultdict(list)
counts = []
with open(sys.argv[1]) as f:
    for row in csv.DictReader(f, delimiter="\t"):
        if row["program"].startswith("#"):
            counts.append(row["program"])
        else:
            groups[row["program"], row["engine"], row["phase"]].append(row)
if len(counts) != len(SOURCES):
    raise ValueError("incomplete differential checks")
print(*counts, sep="\n")


def metric(phase, key, factor=1):
    rows = groups[name, engine, phase]
    if [int(row["round"]) for row in rows] != list(range(ROUNDS)):
        raise ValueError((name, engine, phase))
    return round(median(float(r[key]) for r in rows) / factor, 3)


print("program engine build_ms object_ms link_ms build_MiB stripped_B small_us large_us large_KiB small_kernel_ns large_kernel_ns")
for name in SOURCES:
    for engine in ENGINES:
        stock = engine == "stock"
        print(name, engine, metric("build", "elapsed_ns", 1e6),
              "-" if stock else metric("build", "emit_ns", 1e6),
              "-" if stock else metric("build", "link_ns", 1e6),
              metric("build", "peak_KiB", 1024), int(metric("build", "stripped_B")),
              metric("short", "elapsed_ns", 1e3), metric("large", "elapsed_ns", 1e3),
              metric("large", "peak_KiB"),
              "-" if stock else metric("short", "kernel_ns"),
              "-" if stock else metric("large", "kernel_ns"))
