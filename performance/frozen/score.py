"""Audit a repeat.sh result directory or the published snapshot."""

from pathlib import Path
from statistics import median
import sys

here = Path(__file__).resolve().parent
folder = Path(sys.argv[1]) if len(sys.argv) > 1 else here / "specialize"
names = [line.split("\t")[0] for line in (here / "cases.txt").read_text().splitlines()]
assert len(set(names)) == len(names) == 50
for mode in ("default", "trained"):
    runs = []
    for trial in range(1, 4):
        path = folder / f"{mode}-{trial}.tsv"
        rows = [line.split("\t") for line in path.read_text().splitlines()]
        assert [row[0] for row in rows] == names, path
        ratios = []
        for name, rust, tessera, ratio, verdict in rows:
            r, t, q = map(float, (rust, tessera, ratio))
            assert min(r, t, q) > 0 and verdict in ("pass", "slow"), name
            # Microseconds and ratios are rounded independently.
            assert abs(t - q*r) <= 0.00005*(1 + q) + 0.0005*r + 1e-7, name
            assert q == 2 or (q < 2) == (verdict == "pass"), name
            ratios.append(q)
        runs.append(ratios)
        print(path.name, "passes", sum(row[4] == "pass" for row in rows),
              "wins", sum(q < 1 for q in ratios), "median", round(median(ratios), 4))
    cases = list(zip(*runs))
    print(mode, "wins in every run", sum(max(q) < 1 for q in cases),
          "median wins", sum(median(q) < 1 for q in cases),
          "at least 10% less time in every run", sum(max(q) <= 0.9 for q in cases))
    print("Largest ratios:", sorted(((median(q), name) for name, q in zip(names, cases)),
                                    reverse=True)[:5])
