"""Check the frozen decisions and recompute paired costs from the raw rows."""

import csv
import re
from collections import Counter
from pathlib import Path
from statistics import median

root = Path(__file__).resolve().parent


def read(path):
    with (root / path).open() as f:
        return list(csv.DictReader(f, delimiter="\t"))


def decision(t):
    return tuple(
        t[k] for k in ("case", "arm", "budget", "observations", "status", "formula")
    )


previous = [
    decision(t) for t in read("../groups/first.tsv") if t["arm"] in ("unit", "fallback")
]
known = set()
for name in ("replay", "first"):
    rows = read(name + ".tsv")
    if name == "replay":
        assert list(map(decision, rows)) == previous
    assert len(rows) == 144
    assert all(int(t["observations"]) <= int(t["budget"]) for t in rows)
    assert Counter(t["status"] for t in rows) == {"pass": 72, "none": 72}
    assert sum(t["lean_ms"].isdigit() for t in rows) == 42
    answers = {t["formula"] for t in rows if t["status"] == "pass"}
    print(name, len(answers), "distinct,", len(known & answers), "repeated")
    known.update(answers)
    setup = (root / (name + "-index.txt")).read_text()
    for arm in ("unit", "fallback"):
        cost = int(re.search(rf"{arm} preparation (\d+)", setup)[1])
        tasks = [t for t in rows if t["arm"] == arm and t["budget"] == "24"]
        assert [int(t["case"]) for t in tasks] == list(range(1, 25))
        assert all(t["status"] == "pass" for t in tasks)
        print(
            arm,
            "setup ns",
            cost,
            "observations",
            sum(int(t["observations"]) for t in tasks),
        )
        for subset in (tasks[:18], tasks[18:], tasks):
            old = [int(t["search_ns"]) for t in subset]
            new = [int(t["prepared_ns"]) for t in subset]
            ratios = [b / a for a, b in zip(old, new)]
            wins = sum(r < 0.95 for r in ratios)
            losses = sum(r > 1.05 for r in ratios)
            print(len(subset), round(median(ratios), 4), wins, "wins", losses, "losses")
        print(
            "24 tasks ns, rebuilt vs prepared incl. setup:", sum(old), sum(new) + cost
        )
