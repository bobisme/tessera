#!/usr/bin/env -S uv run --python 3.12
# /// script
# requires-python = ">=3.12"
# ///
"""Rewrites that carry their assumptions: saturate once, answer for every contract.

Claims under test (notes/brainstorm.md, "Rewrites that remember their assumptions"):

1. Tag every rewrite with the assumptions it needs. Give every equivalent
   plan a label: the minimal sets of assumptions under which it equals the
   source. Labels compose like provenance (alternatives join, steps union,
   supersets are absorbed), so one saturation computes them all.
2. The labels answer every contract at once. For each of the 2^k subsets of
   assumptions, the plans whose label fits inside the subset are exactly the
   plans a fresh saturation reaches using only the rules that subset allows.
3. Refuting an assumption removes the plans that depended on it and no others,
   and the saving each unproved assumption would unlock can be read off.

Run:  uv run --python 3.12 verification/10_assumption_labels.py
"""

from __future__ import annotations

import itertools
import math
from collections import deque

Plan = tuple[str, ...]
Label = frozenset[frozenset[str]]

REORDER = "∑ may reorder"  # true for integers and for a correctly rounded ∑; false for a float left fold
EXACT = "× distributes exactly"  # true in ℤ and ℚ; false for floats and for saturating arithmetic
ORDER = "values totally ordered"  # false when NaN may occur
RANGE = "no overflow"  # needed for x ↦ 3x to be increasing in fixed-width integers

RULES: list[tuple[Plan, Plan, set[str]]] = [
    (("⇌", "⇌"), (), set()),
    (("sort", "sort"), ("sort",), set()),
    (("⇌", "∑"), ("∑",), {REORDER}),
    (("sort", "∑"), ("∑",), {REORDER}),
    (("×3", "∑"), ("∑", "×3"), {EXACT}),
    (("⇌", "sort"), ("sort",), {ORDER}),
    (("×3", "sort"), ("sort", "×3"), {RANGE, ORDER}),
    (("×3", "⇌"), ("⇌", "×3"), set()),
    (("sort", "/↥"), ("/↥",), {ORDER}),
    (("⇌", "/↥"), ("/↥",), {ORDER}),
    (("◴", "/↥"), ("/↥",), set()),
    (("×3", "/↥"), ("/↥", "×3"), {RANGE, ORDER}),
    (("sort", "⊣"), ("/↥",), {ORDER}),
]
ASSUMPTIONS = sorted({a for *_, needs in RULES for a in needs})
REDUCERS = {"∑", "/↥", "⊣"}


def neighbors(plan: Plan, limit: int, allowed=None):
    """Plans one rewrite away, with the assumptions that rewrite needs."""
    for lhs, rhs, needs in RULES:
        if allowed is not None and not needs <= allowed:
            continue
        for a, b in ((lhs, rhs), (rhs, lhs)):
            for i in range(len(plan) - len(a) + 1):
                if plan[i : i + len(a)] == a and len(plan) - len(a) + len(b) <= limit:
                    yield plan[:i] + b + plan[i + len(a) :], frozenset(needs)


def minimize(sets) -> Label:
    sets = set(sets)
    return frozenset(s for s in sets if not any(t < s for t in sets))


def labels(source: Plan) -> dict[Plan, Label]:
    """One saturation. label[p] = minimal assumption sets under which p equals the source."""
    label: dict[Plan, Label] = {source: frozenset({frozenset()})}
    work = deque([source])
    while work:
        plan = work.popleft()
        for nxt, needs in neighbors(plan, len(source)):
            merged = minimize(set(label.get(nxt, ())) | {s | needs for s in label[plan]})
            if merged != label.get(nxt):
                label[nxt] = merged
                work.append(nxt)
    return label


def reachable(source: Plan, granted: frozenset[str]) -> set[Plan]:
    """A fresh saturation that may only use rules whose assumptions are granted."""
    seen, work = {source}, deque([source])
    while work:
        for nxt, _ in neighbors(work.popleft(), len(source), granted):
            if nxt not in seen:
                seen.add(nxt)
                work.append(nxt)
    return seen


def cost(plan: Plan, n: int = 1_000_000) -> float:
    total, scalar = 0.0, False
    for op in plan:
        total += 1 if scalar else n * math.log2(n) if op == "sort" else n
        scalar = scalar or op in REDUCERS
    return total


def show(plan: Plan) -> str:
    return " → ".join(plan) if plan else "·"


def study(source: Plan):
    label = labels(source)
    subsets = [frozenset(c) for k in range(len(ASSUMPTIONS) + 1) for c in itertools.combinations(ASSUMPTIONS, k)]
    agree = sum({p for p, lab in label.items() if any(s <= g for s in lab)} == reachable(source, g) for g in subsets)
    print(f"\nsource  {show(source)}   cost {cost(source):,.0f}")
    print(f"  one saturation: {len(label)} equivalent plans, {len({s for lab in label.values() for s in lab})} distinct assumption sets")
    print(f"  labels agree with a fresh restricted saturation for {agree} of {len(subsets)} subsets of assumptions")

    best = {g: min((p for p, lab in label.items() if any(s <= g for s in lab)), key=lambda p: (cost(p), p != source, p)) for g in subsets}
    shown = set()
    for g in sorted(subsets, key=lambda g: (len(g), sorted(g))):
        if best[g] not in shown and all(best[h] != best[g] for h in subsets if h < g):
            shown.add(best[g])
            needs = ", ".join(sorted(g)) or "nothing"
            print(f"  granted {needs:<62} best plan  {show(best[g]):<18} cost {cost(best[g]):>12,.0f}")

    nothing, everything = frozenset(), frozenset(ASSUMPTIONS)
    print("  worth of each obligation:")
    for a in ASSUMPTIONS:
        alone = cost(best[nothing]) / cost(best[frozenset({a})])
        last = cost(best[everything - {a}]) / cost(best[everything])
        print(f"    {a:<24} proved alone: {alone:>12,.1f}x   proved last: {last:>12,.1f}x")
    return label


def main():
    print(f"{len(RULES)} rewrites, {len(ASSUMPTIONS)} assumptions: " + "; ".join(ASSUMPTIONS))
    for source in (("⇌", "×3", "sort", "∑"), ("×3", "sort", "⇌", "◴", "/↥"), ("⇌", "sort", "×3", "⊣")):
        study(source)

    # Refutation: dropping an assumption must remove exactly the plans that needed it.
    source = ("⇌", "×3", "sort", "∑")
    label = labels(source)
    for a in ASSUMPTIONS:
        survivors = {p for p, lab in label.items() if any(a not in s for s in lab)}
        assert survivors == reachable(source, frozenset(ASSUMPTIONS) - {a}), a
    print(f"\nrefuting any one assumption leaves exactly the plans a saturation without it finds ({len(ASSUMPTIONS)} of {len(ASSUMPTIONS)} checked)")


if __name__ == "__main__":
    main()
