"""Validate the original sample grid and follow-up benchmark inputs."""
import csv
from collections import Counter
from bench import workloads
from check import ROOT, SOURCES

rows = Counter((r["program"], r["mode"]) for r in
               csv.DictReader((ROOT/"results.tsv").read_text().splitlines(), delimiter="\t"))
names = [name for name, _, _, _ in workloads()]
assert len(set(names)) == 9 and all(SOURCES[name].is_file() for name in names)
assert rows == Counter({(n, m): 5 for n in names for m in ("clif", "llvm", "stock")})
print("9 workloads, 135 prior samples; follow-up grid ready")
