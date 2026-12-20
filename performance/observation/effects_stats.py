#!/usr/bin/env python3
"""Summarize effects.rs paired measurements; input is the raw TSV."""
import csv
import random
import statistics
import sys
from collections import defaultdict


def p99(values):
    return sorted(values)[(99 * len(values) + 99) // 100 - 1]


def samples(pairs, key):
    return [int(value) for pair in pairs for value in pair[key].split(",")]


groups = defaultdict(list)
with open(sys.argv[1]) as raw:
    for row in csv.DictReader(raw, delimiter="\t"):
        groups[row["workload"], row["mode"]].append(row)

print("workload\tmode\tpairs\toff_ns/call\ton_ns/call\tratio\tlo95\thi95\toff_p99_ns\ton_p99_ns\ton_setup_ns\tdrain_ns\tretained/batch\tunsampled/batch\tcapacity_drops/batch\trate_drops/batch")
median = statistics.median
rng = random.Random(981722)
for (workload, mode), pairs in groups.items():
    base = [int(pair["off_ns"]) / int(pair["calls"]) for pair in pairs]
    on = [int(pair["on_ns"]) / int(pair["calls"]) for pair in pairs]
    ratios = [right / left for left, right in zip(base, on)]
    bootstrap = sorted(median(rng.choices(ratios, k=len(ratios))) for _ in range(10_000))
    off_calls = samples(pairs, "off_calls_ns")
    on_calls = samples(pairs, "on_calls_ns")
    assert len(off_calls) == len(on_calls) >= 10_000
    columns = (workload, mode, len(pairs), f"{median(base):.1f}", f"{median(on):.1f}",
               f"{median(ratios):.4f}", f"{bootstrap[250]:.4f}", f"{bootstrap[9749]:.4f}",
               p99(off_calls), p99(on_calls))
    health = ("on_setup_ns", "drain_ns", "retained", "unsampled", "capacity_drops", "rate_drops")
    medians = [round(median(int(pair[key]) for pair in pairs)) for key in health]
    print(*columns, *medians, sep="\t")
