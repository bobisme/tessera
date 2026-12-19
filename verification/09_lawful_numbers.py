#!/usr/bin/env -S uv run --python 3.12
# /// script
# requires-python = ">=3.12"
# dependencies = ["numpy"]
# ///
"""When do machine numbers obey the laws the optimizer wants to use?

Claims under test (notes/brainstorm.md, "Laws choose the plan"):

1. A left-to-right float sum depends on the order of its input, so no plan
   that reorders, tiles or parallelizes it is equivalent to it.
2. Define ∑ as the correctly rounded value of the exact sum and it becomes a
   function of the multiset of inputs. It is then a lawful commutative monoid
   reduction, provided chunks hand each other exact partial sums and rounding
   happens once, where the value is observed.
3. Fixed-width integers: wrapping is a ring homomorphism from ℤ to ℤ/2⁶⁴. An
   expression built from + - × may overflow in the middle and still be exact
   at the end. One comparison, division, minimum or maximum breaks that.
4. A fork of reductions is one reduction over a product monoid. For variance
   the textbook carrier (n, Σx, Σx²) is exact over ℚ and loses every digit in
   floats; the carrier (n, mean, M2) with the pairwise merge keeps them.

Run:  uv run --python 3.12 verification/09_lawful_numbers.py
"""

from __future__ import annotations

import math
import random
import time
from fractions import Fraction

import numpy as np

# ------------------------------------------------------------ 1, 2: sums


def messy(rng: random.Random, n: int) -> list[float]:
    """Mixed magnitudes and signs, with exact cancellations planted."""
    xs = [rng.uniform(-1, 1) * 10.0 ** rng.randint(-12, 12) for _ in range(n)]
    for _ in range(n // 4):
        big = rng.uniform(1, 9) * 10.0 ** rng.randint(8, 15)
        xs += [big, -big]
    rng.shuffle(xs)
    return xs


def exact(xs) -> Fraction:
    return sum(map(Fraction, xs), Fraction(0))


def fold(xs) -> float:
    """The plain left-to-right float sum. (Python's own sum() has compensated since 3.12.)"""
    acc = 0.0
    for x in xs:
        acc += x
    return acc


def grow(partials: list[float], x: float) -> None:
    """Add x to a list of floats whose exact sum is the running total (Shewchuk)."""
    i = 0
    for y in partials:
        if abs(x) < abs(y):
            x, y = y, x
        hi = x + y
        lo = y - (hi - x)
        if lo:
            partials[i] = lo
            i += 1
        x = hi
    partials[i:] = [x]


def exact_state(xs) -> list[float]:
    partials: list[float] = []
    for x in xs:
        grow(partials, x)
    return partials


def merge(a: list[float], b: list[float]) -> list[float]:
    out = list(a)
    for x in b:
        grow(out, x)
    return out


def sums(rng: random.Random):
    xs = messy(rng, 800)
    naive, compensated, rounded = set(), set(), set()
    for _ in range(1000):
        rng.shuffle(xs)
        naive.add(fold(xs))
        compensated.add(sum(xs))
        rounded.add(math.fsum(xs))
    truth = float(exact(xs))
    worst = max(abs(v - truth) for v in naive)
    print(f"one multiset of {len(xs):,} floats, 1,000 orders (true sum {truth:.6g}):")
    print(f"  left-to-right sum: {len(naive)} different results, worst error {worst:.3g}")
    print(f"  compensated sum (Python's sum since 3.12): {len(compensated)} different results")
    print(f"  correctly rounded sum: {len(rounded)} result, equal to the rounded exact sum: {rounded == {truth}}")

    agree = 0
    for _ in range(3000):
        ys = messy(rng, rng.randint(0, 60))
        agree += math.fsum(ys) == float(exact(ys))
    print(f"  fsum equals the rounded exact rational sum on {agree:,} of 3,000 random inputs")

    exact_ok = rounded_bad = 0
    trials = 3000
    for _ in range(trials):
        ys = messy(rng, rng.randint(2, 60))
        cuts = sorted(rng.sample(range(len(ys) + 1), k=min(len(ys), rng.randint(1, 5))))
        chunks = [ys[a:b] for a, b in zip([0] + cuts, cuts + [len(ys)])]
        state: list[float] = []
        for chunk in rng.sample(chunks, len(chunks)):  # any order, any grouping
            state = merge(state, exact_state(chunk))
        exact_ok += math.fsum(state) == math.fsum(ys)
        rounded_bad += math.fsum(math.fsum(c) for c in chunks) != math.fsum(ys)
    print(f"  chunks merged with exact partial sums: {exact_ok:,} of {trials:,} equal the whole-array result")
    print(f"  chunks rounded before merging: {rounded_bad:,} of {trials:,} differ from it")

    arr = np.array(messy(rng, 500_000))
    lst = arr.tolist()
    timings = {}
    for label, fn in (("left fold", lambda: fold(lst)), ("compensated", lambda: sum(lst)), ("correctly rounded", lambda: math.fsum(lst)), ("numpy pairwise", lambda: float(arr.sum()))):
        best = float("inf")
        for _ in range(5):
            t0 = time.perf_counter()
            fn()
            best = min(best, time.perf_counter() - t0)
        timings[label] = best * 1e3
    print(f"  cost on {len(lst):,} floats: " + ", ".join(f"{k} {v:.2f} ms" for k, v in timings.items()))
    right = math.fsum(lst)
    print(f"  relative error against the correctly rounded sum: left fold {abs(fold(lst) - right) / abs(right):.2g}, numpy pairwise {abs(float(arr.sum()) - right) / abs(right):.2g}")


# ------------------------------------------------------------ 3: wrapping integers

M = 1 << 64


def wrap(x: int) -> int:
    return (x + (M >> 1)) % M - (M >> 1)


def random_tree(rng: random.Random, depth: int, ops: str):
    if depth == 0 or rng.random() < 0.2:
        return rng.choice((rng.randint(-9, 9), rng.randint(-(2**62), 2**62), rng.randint(-(2**31), 2**31)))
    return (rng.choice(ops), random_tree(rng, depth - 1, ops), random_tree(rng, depth - 1, ops))


OPS = {
    "+": lambda a, b: a + b,
    "-": lambda a, b: a - b,
    "*": lambda a, b: a * b,
    "m": min,
    "<": lambda a, b: int(a < b),
    "/": lambda a, b: a // b if b else 0,
}


def evaluate(tree, wrapping: bool):
    """Returns (value, whether any intermediate left the 64-bit range)."""
    if isinstance(tree, int):
        return tree, False
    op, left, right = tree
    (a, oa), (b, ob) = evaluate(left, wrapping), evaluate(right, wrapping)
    v = OPS[op](a, b)
    over = oa or ob or not -(M >> 1) <= v < (M >> 1)
    return (wrap(v) if wrapping else v), over


def integers(rng: random.Random):
    for label, ops in (("+ - ×", "+-*"), ("+ - × min", "+-*m"), ("+ - × <", "+-*<"), ("+ - × ÷", "+-*/")):
        same = overflowed = fits = wrong_but_fits = 0
        trials = 20_000
        for _ in range(trials):
            tree = random_tree(rng, 5, ops)
            true, _ = evaluate(tree, wrapping=False)
            got, over = evaluate(tree, wrapping=True)
            same += got == wrap(true)
            if over:
                overflowed += 1
                if -(M >> 1) <= true < (M >> 1):
                    fits += 1
                    wrong_but_fits += got != true
        print(f"  {label:<10} wrapped result = exact result mod 2⁶⁴ on {same:>6,} of {trials:,}; "
              f"{fits:,} overflowed inside yet fit at the end, {wrong_but_fits:,} of those came out wrong")


# ------------------------------------------------------------ 4: variance carriers


def var_definition(xs) -> Fraction:
    n = len(xs)
    mean = exact(xs) / n
    return exact((Fraction(x) - mean) ** 2 for x in xs) / n


def var_sums_exact(xs) -> Fraction:
    n, s1, s2 = len(xs), exact(xs), exact(Fraction(x) ** 2 for x in xs)
    return s2 / n - (s1 / n) ** 2


def var_sums_float(xs) -> float:
    n, s1, s2 = len(xs), 0.0, 0.0
    for x in xs:
        s1 += x
        s2 += x * x
    return s2 / n - (s1 / n) ** 2


def var_merge(a, b):
    """(n, mean, M2) with M2 = Σ(x - mean)²: the pairwise merge of Chan, Golub and LeVeque."""
    (na, ma, qa), (nb, mb, qb) = a, b
    if na == 0:
        return b
    if nb == 0:
        return a
    n, d = na + nb, mb - ma
    return n, ma + d * nb / n, qa + qb + d * d * na * nb / n


def var_tree(xs) -> float:
    def go(lo, hi):
        if hi - lo == 1:
            return (1, xs[lo], 0.0)
        mid = (lo + hi) // 2
        return var_merge(go(lo, mid), go(mid, hi))

    n, _, m2 = go(0, len(xs))
    return m2 / n


def variance(rng: random.Random):
    ok = sum(var_definition(xs) == var_sums_exact(xs) for xs in ([rng.randint(-50, 50) for _ in range(rng.randint(1, 30))] for _ in range(2000)))
    print(f"  over ℚ, (n, Σx, Σx²) equals the definition on {ok:,} of 2,000 random inputs")
    print(f"  {'offset':>8}{'true variance':>16}{'(n, Σx, Σx²) in floats':>26}{'(n, mean, M2) merged':>24}")
    for offset in (0.0, 1e4, 1e6, 1e8, 1e9, 1e12):
        xs = [offset + rng.uniform(0, 1) for _ in range(10_000)]
        truth = float(var_definition(xs))
        print(f"  {offset:>8.0e}{truth:>16.10f}{var_sums_float(xs):>26.10g}{var_tree(xs):>24.10f}")
    xs = [1e9 + rng.uniform(0, 1) for _ in range(4096)]
    left = right = (0, 0.0, 0.0)
    for x in xs:
        left = var_merge(left, (1, x, 0.0))
    for x in reversed(xs):
        right = var_merge((1, x, 0.0), right)
    print(f"  the stable merge is associative only up to rounding: two groupings differ by {abs(left[2] - right[2]) / left[2]:.2g} (relative)")


if __name__ == "__main__":
    rng = random.Random(2026)
    sums(rng)
    print("\nfixed-width integers, 20,000 random expressions of depth 5 per row:")
    integers(rng)
    print("\nvariance as one reduction over a product monoid:")
    variance(rng)
