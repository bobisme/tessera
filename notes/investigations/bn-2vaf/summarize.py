"""Summarize a scored run: python summarize.py results.tsv

Prints solved cases (exact expansion and Lean both pass) by family, arm and
budget, every accepted formula that failed either check, median search time,
and the three conditions of the decision in protocol.md."""

import statistics
import sys
from collections import defaultdict

ARMS = ["cold", "bookA", "bookB", "short", "short9", "short3"]
EARLIER = ["cold", "bookA", "bookB"]
BUDGETS = [6, 11, 16, 24, 64]

rows = []
with open(sys.argv[1]) as f:
    header = f.readline().rstrip("\n").split("\t")
    for line in f:
        rows.append(dict(zip(header, line.rstrip("\n").split("\t"))))

families = list(dict.fromkeys(r["family"] for r in rows))
cases = defaultdict(set)
for r in rows:
    cases[r["family"]].add(r["case"])
solved = defaultdict(int)
for r in rows:
    if r["status"] == "pass":
        solved[r["family"], r["arm"], int(r["budget"])] += 1

print("## Solved cases (expansion and Lean pass)\n")
print("| family | arm | " + " | ".join(str(b) for b in BUDGETS) + " |")
print("|---|---|" + "---|" * len(BUDGETS))
for family in families:
    n = len(cases[family])
    for arm in ARMS:
        cells = [f"{solved[family, arm, b]}/{n}" for b in BUDGETS]
        print(f"| {family} | {arm} | " + " | ".join(cells) + " |")

print("\n## Accepted formulas that failed a check\n")
bad = [r for r in rows if r["status"] in ("WRONG", "unproved", "error")]
if not bad:
    print("None.")
for r in bad:
    print(f"- case {r['case']} {r['family']} {r['arm']} budget {r['budget']}: "
          f"{r['status']} `{r['formula']}`")

print("\n## Median search time, microseconds, over all cases and budgets\n")
print("| arm | median | max |")
print("|---|---|---|")
for arm in ARMS:
    us = [int(r["search_us"]) for r in rows if r["arm"] == arm]
    print(f"| {arm} | {statistics.median(us):.0f} | {max(us)} |")

held_out = [f for f in families if f not in ("outside", "controls")]


def at(arm, budget, family_list):
    return sum(solved[f, arm, budget] for f in family_list)


short11 = at("short", 11, held_out)
best = max(EARLIER, key=lambda a: at(a, 11, held_out))
outside = [r for r in rows if r["family"] == "outside" and r["arm"] == "short"
           and r["status"] not in ("none", "error")]
short_bad = [r for r in bad if r["arm"] == "short"]
print("\n## Decision\n")
print(f"1. short solves {short11} held-out cases at 11 observations; "
      f"best earlier arm {best} solves {at(best, 11, held_out)}: "
      f"{'met' if short11 > at(best, 11, held_out) else 'NOT met'}")
print(f"2. outside cases with an accepted short formula: {len(outside)}: "
      f"{'met' if not outside else 'NOT met'}")
print(f"3. accepted short formulas failing expansion or Lean: {len(short_bad)}: "
      f"{'met' if not short_bad else 'NOT met'}")
