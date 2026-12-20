"""Verify the corrected routing runs against both frozen result sets."""

import csv
from pathlib import Path
from statistics import median

root = Path(__file__).parent


def read(name):
    with (root / (name + ".tsv")).open() as f:
        return list(csv.DictReader(f, delimiter="\t"))


def key(t):
    return tuple(
        t[k] for k in ("case", "arm", "budget", "observations", "status", "formula")
    )


def report(rows):
    for arm in ("unit", "fallback", "screen", "rank", "both"):
        cells = []
        for budget in ("11", "16", "24"):
            group = [r for r in rows if r["budget"] == budget and r["arm"] == arm]
            assert len(group) == len(rows) // 15
            cells.append(
                (
                    sum(t["status"] == "pass" for t in group),
                    sum(int(t["observations"]) for t in group),
                )
            )
        baseline = [
            int(t["search_ns"])
            for t in rows
            if t["budget"] == "24" and t["arm"] == "fallback"
        ]
        times = [int(t["search_ns"]) for t in group]
        ratios = [t / b for t, b in zip(times, baseline, strict=True)]
        print(arm, cells, median(times), round(median(ratios), 3), sum(times))


prior = {r["formula"] for r in read("../groups/first") if r["status"] == "pass"}
for name, size in (("replay", 24), ("first", 32)):
    rows = read(name + "-corrected")
    with (root / (name + ".tsv")).open() as f:
        raw = list(csv.reader(f, delimiter="\t"))[1:]
    assert len(rows) == len(raw) == size * 15
    changed = 0
    for a, b in zip(raw, rows, strict=True):
        assert len(a) == 9 and int(b["observations"]) <= int(b["budget"])
        assert tuple(a[:4] + a[8:]) == key(b)[:4] + key(b)[5:]
        assert b["status"] in ("pass", "none")
        if a[6] != b["status"]:
            assert (a[6], b["status"]) == ("proof-failed", "pass")
            changed += 1
    assert changed == (40 if name == "first" else 0)
    answers = set()
    for i in range(size):
        group = rows[i * 15 : i * 15 + 15]
        assert all(t["status"] == "pass" for t in group[-5:])
        formulas = {t["formula"] for t in group if t["status"] == "pass"}
        assert len(formulas) == 1
        answers.update(formulas)
    print(
        name,
        len(answers),
        "distinct",
        len(answers & prior),
        "overlap",
        sum(t["lean_ms"].isdigit() for t in rows),
        "proofs",
    )
    prior.update(answers)
    if name == "replay":
        assert [key(t) for t in rows if t["arm"] in ("unit", "fallback")] == [
            key(t) for t in read("../prepared/first")
        ]
        report(rows)
    else:
        report(rows[:240])
        report(rows[240:])
