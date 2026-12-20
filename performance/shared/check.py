"""Verify replay decisions and summarize shared inputs and validation choices."""

import csv
import json
from pathlib import Path
from statistics import median

root = Path(__file__).parent


def read(name):
    with (root / (name + ".tsv")).open() as f:
        return list(csv.DictReader(f, delimiter="\t"))


def key(r):
    return tuple(
        r[k] for k in ("case", "arm", "budget", "observations", "status", "formula")
    )


prior = [
    key(r)
    for r in read("../routing/first-corrected")
    if r["arm"] in ("fallback", "both")
]
known = set()
for name in ("replay", "first"):
    rows = read(name)
    assert len(rows) == 480
    if name == "replay":
        assert [key(r) for r in rows if r["arm"] in ("fallback", "both")] == prior
    for r in rows:
        trace = json.loads(r["trace"])
        assert (
            len(set(map(tuple, trace)))
            == len(trace)
            == int(r["observations"])
            <= int(r["budget"])
        )
        assert r["status"] in ("pass", "none")
    answers = set()
    for i in range(32):
        group = rows[i * 15 : i * 15 + 15]
        assert all(r["status"] == "pass" for r in group[-5:])
        formulas = {r["formula"] for r in group if r["status"] == "pass"}
        assert len(formulas) == 1
        answers.update(formulas)
    print(
        name,
        len(answers),
        "distinct",
        len(answers & known),
        "repeats",
        sum(r["lean_ms"].isdigit() for r in rows),
        "proofs",
    )
    known.update(answers)
    print(
        "validation traces differ",
        sum(
            a["trace"] != b["trace"]
            for a, b in zip(rows[3::5], rows[4::5], strict=True)
        ),
    )
    for start in (0, 240):
        for arm in ("fallback", "both", "shared", "fixed", "adaptive"):
            cells = []
            for budget in ("11", "16", "24"):
                group = [
                    r
                    for r in rows[start : start + 240]
                    if r["arm"] == arm and r["budget"] == budget
                ]
                assert len(group) == 16
                cells.append(
                    (
                        sum(r["status"] == "pass" for r in group),
                        sum(int(r["observations"]) for r in group),
                    )
                )
            print(start // 240, arm, cells, median(int(r["search_ns"]) for r in group))
