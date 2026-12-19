#!/usr/bin/env -S uv run --python 3.12
# /// script
# requires-python = ">=3.12"
# ///
"""Exhaustive testing up to the symmetry a type scheme guarantees (day 1).

Claims under test (notes/brainstorm.md, "Evidence upgrades"):

1. A function that only compares elements for equality (`Eq a => a[n] -> ...`)
   commutes with every injective relabelling. Its behaviour on all inputs of
   length n is therefore fixed by its behaviour on one input per equality
   pattern. There are Bell(n) patterns, whatever the element type.
2. A function that also orders elements (`Ord a`) commutes only with strictly
   increasing relabellings. The canonical inputs are then the weak orders,
   counted by the Fubini numbers.
3. The reduction is sound only when the plan under test has the same type
   scheme. A plan that breaks ties by value passes every equality-pattern test
   and is still wrong.
4. The brainstorm lists `longest_is_maximal` as SAMPLED. Colors live on a
   wheel, so no relabelling symmetry applies, yet the law is small enough to
   settle outright for every input of length <= 8.

Run:  uv run --python 3.12 verification/02_orbit_testing.py [--oeis]
"""

from __future__ import annotations

import itertools
import json
import random
import sys
import urllib.request
from collections import Counter
from math import prod

# ------------------------------------------------------------ canonical inputs


def equality_patterns(n):
    """Restricted growth strings: one input per way positions can be equal."""

    def go(prefix, used):
        if len(prefix) == n:
            yield tuple(prefix)
            return
        for v in range(used + 1):
            yield from go(prefix + [v], max(used, v + 1))

    yield from go([], 0)


def weak_orders(n):
    """One input per way positions can be ordered, ties allowed."""
    for pattern in equality_patterns(n):
        k = max(pattern, default=-1) + 1
        for perm in itertools.permutations(range(k)):
            yield tuple(perm[v] for v in pattern)


# ------------------------------------------------------------ day 1 ranking


def top3_reference(xs, descending):
    """Distinct values by frequency; ties keep first appearance. Full stable sort."""
    counts = Counter(xs)  # insertion order is first appearance
    return tuple(sorted(counts, key=lambda k: -counts[k] if descending else counts[k])[:3])


def top3_selection(xs, descending):
    """Plan: one pass, three slots, never sorts. Ties resolved by position."""
    best: list[tuple[int, int, object]] = []
    for pos, (key, c) in enumerate(Counter(xs).items()):
        entry = (-c if descending else c, pos, key)
        if len(best) < 3 or entry[:2] < best[-1][:2]:
            best.append(entry)
            best.sort(key=lambda e: e[:2])
            del best[3:]
    return tuple(key for _, _, key in best)


def top3_reversed(xs, descending):
    """Invalid plan from the notes: get 'descending' by reversing 'ascending'."""
    counts = Counter(xs)
    asc = sorted(counts, key=lambda k: counts[k])
    return tuple((asc[::-1] if descending else asc)[:3])


def top3_last_seen(xs, descending):
    """Invalid plan: ties resolved by last appearance."""
    counts = Counter(xs)
    last = {v: i for i, v in enumerate(xs)}
    return tuple(sorted(counts, key=lambda k: (-counts[k] if descending else counts[k], last[k]))[:3])


def top3_by_value(xs, descending):
    """Invalid plan that needs Ord on elements: ties resolved by smaller value."""
    counts = Counter(xs)
    return tuple(sorted(counts, key=lambda k: (-counts[k] if descending else counts[k], k))[:3])


PLANS = {
    "bounded selection": top3_selection,
    "reverse the ascending ranking": top3_reversed,
    "ties by last appearance": top3_last_seen,
    "ties by value": top3_by_value,
}


def first_disagreement(plan, inputs_by_length, max_len):
    tested = 0
    for n in range(max_len + 1):
        for xs in inputs_by_length(n):
            tested += 1
            for desc in (True, False):
                if plan(xs, desc) != top3_reference(xs, desc):
                    return xs, desc, tested
    return None, None, tested


def relabel_law(plan, rng, increasing_only, trials=3000):
    """f(map g xs) == map g (f xs) for random injective (or increasing) g."""
    for _ in range(trials):
        xs = tuple(rng.randrange(6) for _ in range(rng.randrange(9)))
        image = rng.sample(range(100), 6)
        if increasing_only:
            image.sort()
        g = dict(enumerate(image))
        for desc in (True, False):
            if plan(tuple(g[x] for x in xs), desc) != tuple(g[v] for v in plan(xs, desc)):
                return xs, image
    return None


def travel(xs):
    """Day 2: clockwise distance around a six-color wheel, starting at red (0)."""
    turns, prev = 0, 0
    for x in xs:
        turns += prev >= x
        prev = x
    return 6 * turns + prev


def longest(xs):
    """Day 2: the claimed maximum of travel over all orderings of xs."""
    return 6 * len(xs) - max(-x % 6 for x in xs)


def wheel_laws(max_len=8):
    total = 0
    best: dict[tuple, int] = {}
    for n in range(1, max_len + 1):
        for xs in itertools.product(range(6), repeat=n):
            t = travel(xs)
            assert n <= t <= 6 * n, xs
            key = tuple(sorted(xs))
            if t > best.get(key, -1):
                best[key] = t
            total += 1
    assert travel((1, 4, 4, 5, 4)) == 16 and longest((0, 2, 4, 0, 2, 4)) == 32  # "obbvb", "rybryb"
    attained = sum(best[key] == longest(key) for key in best)
    exceeded = sum(best[key] > longest(key) for key in best)
    print(f"\nwheel laws, every color sequence of length 1..{max_len} ({total:,} inputs, {len(best):,} multisets)")
    print(f"  n <= travel <= 6n: holds on all of them")
    print(f"  travel p <= longest xs for every ordering p: {exceeded} violations")
    print(f"  the bound is attained by some ordering for {attained:,} of {len(best):,} multisets")


def oeis(terms):
    url = "https://oeis.org/search?fmt=json&q=" + ",".join(map(str, terms))
    try:
        req = urllib.request.Request(url, headers={"User-Agent": "curl/8"})
        with urllib.request.urlopen(req, timeout=15) as r:
            data = json.load(r)
        hits = data if isinstance(data, list) else data.get("results") or []
        return f"A{hits[0]['number']:06d} {hits[0]['name']}" if hits else "no match"
    except Exception as e:  # network is optional
        return f"lookup failed ({type(e).__name__})"


def main():
    N = 10
    bell = [sum(1 for _ in equality_patterns(n)) for n in range(N + 1)]
    fubini = [sum(1 for _ in weak_orders(n)) for n in range(8)]
    print("canonical inputs per length")
    print(f"  {'n':>2} {'Eq patterns':>12} {'Ord patterns':>13} {'6 colours':>12} {'64-bit ints':>12}")
    for n in range(N + 1):
        fub = f"{fubini[n]:,}" if n < len(fubini) else ""
        print(f"  {n:>2} {bell[n]:>12,} {fub:>13} {6**n:>12,} {'2^' + str(64 * n):>12}")
    print(f"  all lengths <= 8:  Eq {sum(bell[:9]):,}   6 colours {sum(6**n for n in range(9)):,}")
    if "--oeis" in sys.argv:
        print("  OEIS:", oeis(bell[:10]))
        print("  OEIS:", oeis(fubini[:8]))

    print(f"\nday 1 ranking, plans against the stable-sort reference, all equality patterns of length <= {N}")
    for name, plan in PLANS.items():
        xs, desc, tested = first_disagreement(plan, equality_patterns, N)
        if xs is None:
            print(f"  {name:<32} agrees on all {tested:,} inputs")
        else:
            print(f"  {name:<32} refuted after {tested:,} inputs by {list(xs)} ({'most' if desc else 'least'}): "
                  f"{plan(xs, desc)} vs {top3_reference(xs, desc)}")

    # Through the product: label the first pattern whose top-3 *sets* differ with primes.
    for n in range(N + 1):
        hit = next((xs for xs in equality_patterns(n) if set(top3_reversed(xs, True)) != set(top3_reference(xs, True))), None)
        if hit:
            primes = (2, 3, 5, 7, 11, 13)
            xs = [primes[v] for v in hit]
            print(f"  smallest input where the *products* differ: {xs} -> "
                  f"{prod(top3_reference(xs, True))} (stable) vs {prod(top3_reversed(xs, True))} (reversed)")
            break

    print("\nrelabelling laws (3,000 random cases each); these are what make the reduction sound")
    rng = random.Random(1)
    for name, plan in {"stable-sort reference": top3_reference, **PLANS}.items():
        inj = relabel_law(plan, rng, increasing_only=False)
        inc = relabel_law(plan, rng, increasing_only=True)
        print(f"  {name:<32} injective g: {'holds' if inj is None else 'FAILS on ' + str(list(inj[0]))}"
              f"   increasing g: {'holds' if inc is None else 'FAILS'}")

    xs, desc, tested = first_disagreement(top3_by_value, weak_orders, 6)
    assert xs is not None
    print(f"\n'ties by value' needs Ord. Against weak orders it is refuted after {tested} inputs by {list(xs)}")
    print(f"  ({'most' if desc else 'least'}: {top3_by_value(xs, desc)} vs {top3_reference(xs, desc)})")

    wheel_laws()


if __name__ == "__main__":
    main()
