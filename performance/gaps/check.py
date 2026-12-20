"""Reconcile the original draw and the corrected zero tariff export."""

import csv
from pathlib import Path
from statistics import median


def read(name):
    with Path(__file__).with_name(name).open() as f:
        rows = list(csv.DictReader(f, delimiter="\t"))
    assert len(rows) == 54
    assert all(int(r["queries"]) <= int(r["budget"]) for r in rows)
    return rows


original = read("first.tsv")
fixed = read("corrected.tsv")
for a, b in zip(original, fixed, strict=True):
    assert all(a[k] == b[k] for k in ("case", "bands", "budget", "queries", "hinges"))
    if a["case"] == "1":
        assert (a["status"], b["status"]) == ("proof-failed", "pass")
    else:
        assert a["status"] == b["status"]
print("Only the zero tariff changed status after the export fix.")
for budget in [32, 96, 256]:
    cases = [r for r in fixed[:45] if int(r["budget"]) == budget]
    passed = sum(r["status"] == "pass" for r in cases)
    print(f"Budget {budget}: {passed}/15 tariffs passed.")
assert all(t["status"] == "pass" for t in cases)
counts = [int(r["queries"]) for r in cases]
print(
    f"At 256: median {median(counts)} observations, range {min(counts)} to {max(counts)}."
)
for source in [original, fixed]:
    cases = [r for r in source[3:45] if r["budget"] == "256"]
    for field in ["direct_ns", "binary_ns"]:
        ratios = [int(r[field]) / int(r["sweep_ns"]) for r in cases]
        print(
            f"{field}: {sum(x > 1 for x in ratios)}/14 sweep wins, median ratio {median(ratios):.2f}."
        )
assert [t["status"] for t in fixed[45:]] == ["proof-failed"] * 3 + ["refuted"] * 3 + [
    "proof-failed"
] * 3
print("All three negative controls rejected: two by Lean and one by slope checks.")
