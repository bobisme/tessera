# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Day 1: which observations survive every resolution of an unknown tie order?

Run: uv run --python 3.12 verification/12_ties.py
"""

from collections import Counter
from itertools import permutations, product
from math import prod
from pathlib import Path
from runpy import run_path


def shared_choice():
    # Every key has count one. Both directions use the same within-group order.
    counts = Counter([2, 3, 5, 7])
    orders = list(permutations(counts))
    most = {t: prod(sorted(t, key=counts.get, reverse=True)[:3]) for t in orders}
    least = {t: prod(sorted(t, key=counts.get)[:3]) for t in orders}
    shared = {most[t] - least[t] for t in orders}
    independent = {most[t] - least[u] for t, u in product(orders, repeat=2)}
    assert set(most.values()) == set(least.values()) == {30, 42, 70, 105}
    assert shared == {0} and max(independent) == 75
    print("all tied: possible products", sorted(set(most.values())))
    print("gap with shared/independent order:", sorted(shared), sorted(independent))


def separate():
    """One question for four tie policies, using the implementations in 02."""
    plans = run_path(str(Path(__file__).with_name("02_orbit_testing.py")))["PLANS"]
    for xs in ([2, 5, 3, 3, 2, 5], [2, 3, 7, 5, 2, 7, 5, 3]):
        prefixes = [plan(xs, True) for plan in plans.values()]
        values = [prod(p) for p in prefixes]
        print(xs, "ordered prefixes:", prefixes, "products:", values)
        assert len(set(prefixes)) == 4
        assert len(set(values)) == (1 if len(xs) == 6 else 4)


def observe(counts, k, descending):
    """Return (ordered prefix certain?, selected set certain?, one or two legal prefixes).

    A single witness means the product is certain; two disagree on the product.
    None means take would fail. Sorting here makes witnesses easy to read.
    """
    if k > len(counts):
        return None
    if k == 0:
        return True, True, [()]
    ranked = sorted(counts, key=counts.get, reverse=descending)
    cutoff = counts[ranked[k - 1]]
    tied = [x for x in ranked if counts[x] == cutoff]
    above = tuple(ranked[: ranked.index(tied[0])])
    r = k - len(above)
    sizes = Counter(counts.values())
    ordered = all(sizes[counts[x]] == 1 for x in ranked[:k])
    fixed_set = r == len(tied)
    if fixed_set or 0 in above:
        return ordered, fixed_set, [tuple(ranked[:k])]

    # Share r-1 nonzero keys. At least two distinct choices remain.
    common = tuple(x for x in tied if x != 0)[: r - 1]
    used = set(common)
    choices = [x for x in tied if x not in used]
    return ordered, fixed_set, [above + common + (x,) for x in choices[:2]]


def check(counts, descending):
    target = sorted(counts.values(), reverse=descending)
    legal = [p for p in permutations(counts) if [counts[x] for x in p] == target]
    stats = Counter()
    for k in range(len(counts) + 2):
        result = observe(counts, k, descending)
        if k > len(counts):
            assert result is None
            stats["error"] += 1
            continue
        prefixes = {p[:k] for p in legal}
        values = {prod(p) for p in prefixes}
        ordered, fixed_set, witnesses = result
        assert ordered == (len(prefixes) == 1)
        assert fixed_set == (len(set(map(frozenset, prefixes))) == 1)
        assert set(witnesses) <= prefixes
        assert len({prod(w) for w in witnesses}) == len(witnesses) == min(2, len(values))
        if ordered:
            stats["ordered"] += 1
        elif len(values) == 1:
            stats["product only"] += 1
        else:
            stats["ambiguous product"] += 1
    return stats


def main():
    shared_choice()
    separate()
    xs = [5, 5, 2, 2, 3, 3, 1, 7]
    for sample, desc in [(xs, True), (xs, False), ([0, 0, 2, 3, 5], True)]:
        ordered, fixed_set, witnesses = observe(Counter(sample), 3, desc)
        print(sample, "most" if desc else "least", "ordered:", ordered, "fixed set:", fixed_set)
        print("  products:", [(w, prod(w)) for w in witnesses])

    stats = Counter()
    keys = (-3, -2, -1, 0, 1, 2)
    for profile in product(range(4), repeat=len(keys)):
        counts = {key: n for key, n in zip(keys, profile) if n}
        for desc in (True, False):
            stats.update(check(counts, desc))
    print(f"{4 ** len(keys):,} count profiles, {stats.total():,} observations:", dict(stats))

    # The converse uses cancellation in the integers.
    _, _, choices = observe(Counter([2, 2, 1, 5]), 2, True)
    assert {prod(p) for p in choices} == {2, 10}
    assert {prod(p) % 8 for p in choices} == {2}
    print("wrapping counterexample: 2 and 10 agree mod 8")


if __name__ == "__main__":
    main()
