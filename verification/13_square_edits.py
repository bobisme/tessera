# /// script
# requires-python = ">=3.12"
# dependencies = ["numpy"]
# ///
"""Count squares, compute every one-cell intervention, and preview batches.

Run: uv run --python 3.12 verification/13_square_edits.py
All previews are relative to the same base board. Rebuild after committing.
"""

import random
import runpy
from collections import Counter
from itertools import combinations, product
from pathlib import Path
from statistics import median
from time import perf_counter

plans = runpy.run_path(str(Path(__file__).with_name("08_squares_plans.py")))


def diagonal(p, q):
    """The other diagonal, or None when its endpoints miss the integer lattice."""
    r, c = p
    s, d = q
    if (r + c + s + d) % 2:
        return None
    u = (r + s + d - c) // 2, (c + d + r - s) // 2
    v = (r + s + c - d) // 2, (c + d + s - r) // 2
    return u, v


def index(trees, height, width):
    """For each corner, count squares whose other three corners are present."""
    support = Counter()
    for p, q in combinations(trees, 2):
        opposite = diagonal(p, q)
        if opposite is None:
            continue
        u, v = opposite
        if u in trees and 0 <= v[0] < height and 0 <= v[1] < width:
            support[v] += 1
        if v in trees and 0 <= u[0] < height and 0 <= u[1] < width:
            support[u] += 1
    total, remainder = divmod(sum(support[p] for p in trees), 4)
    assert remainder == 0
    return total, {p: -n if p in trees else n for p, n in support.items()}


def completions(p, q):
    """Two ways to be a side, at most one way to be a diagonal."""
    r, c = p
    s, d = q
    for dr, dc in ((d - c, r - s), (c - d, s - r)):
        yield (r + dr, c + dc), (s + dr, d + dc)
    if (other := diagonal(p, q)) is not None:
        yield other


def preview(trees, base, flips):
    """flips is a set of distinct in-bounds cells. Never scan or copy trees."""
    count, impact = base
    count += sum(impact.get(p, 0) for p in flips)
    edits = list(flips)
    earlier = set()
    for i, p in enumerate(edits):
        for j in range(i + 1, len(edits)):
            q = edits[j]
            sign = 1 if (p in trees) == (q in trees) else -1
            # Mixed difference on the board just BEFORE p, not on the base.
            for u, v in completions(p, q):
                if (u in trees) != (u in earlier) and (v in trees) != (v in earlier):
                    count += sign
        earlier.add(p)
    return count


def local(trees, count, flips):
    """Baseline: toggle in sequence; try every occupied opposite corner."""
    current = trees.copy()
    for p in flips:
        hits = 0
        for q in current:
            if p != q and (other := diagonal(p, q)):
                hits += other[0] in current and other[1] in current
        count += -hits if p in current else hits
        current.symmetric_difference_update({p})
    return count


def board(h, w, trees):
    return ["".join("#" if (r, c) in trees else "." for c in range(w)) for r in range(h)]


def exhaustive():
    cells = list(product(range(3), repeat=2))
    boards = [frozenset(c) for n in range(10) for c in combinations(cells, n)]
    truth = {b: plans["brute"](board(3, 3, b))[1] for b in boards}
    for trees in boards:
        base = index(trees, 3, 3)
        assert base[0] == truth[trees]
        for flips in boards:
            assert preview(trees, base, flips) == truth[trees ^ flips]
    ring = set(cells) - {(1, 1)}
    count, impact = index(ring, 3, 3)
    print(f"3×3: {len(boards) ** 2:,} board/patch pairs match directed-edge enumeration")
    print(f"ring: {count} squares; single flips:", [impact[p] for p in cells])
    assert preview(set(), (0, {}), set(product(range(2), repeat=2))) == 1


def sampled():
    rng = random.Random(13)
    for _ in range(1000):
        h, w = rng.randint(1, 12), rng.randint(1, 12)
        cells = list(product(range(h), range(w)))
        trees = set(rng.sample(cells, rng.randrange(len(cells) + 1)))
        flips = set(rng.sample(cells, rng.randrange(min(16, len(cells)) + 1)))
        base = index(trees, h, w)
        truth = plans["brute"](board(h, w, trees ^ flips))[1]
        assert preview(trees, base, flips) == local(trees, base[0], flips) == truth
    print("1,000 random rectangles: local updates, previews and full recounts agree")


def timed(fn, batch):
    answers = [fn(x) for x in batch]  # warm up
    samples = []
    for _ in range(5):
        start = perf_counter()
        result = [fn(x) for x in batch]
        samples.append((perf_counter() - start) * 1e3 / len(batch))
        assert result == answers
    return answers, median(samples)


def benchmark():
    rng = random.Random(2026)
    n = 141
    cells = list(product(range(n), repeat=2))
    trees = set(rng.sample(cells, 1290))
    (base,), build = timed(lambda t: index(t, n, n), [trees])
    assert base[0] == plans["brute"](board(n, n, trees))[1]
    print(f"generated {n}×{n}, {len(trees):,} trees; index {build:.1f} ms, {len(base[1]):,} nonzero flips")
    print("  flips   preview ms    local ms   full ms   previews to amortize vs best baseline")
    for k in (1, 4, 16, 64, 256):
        batch = [set(rng.sample(cells, k)) for _ in range(8)]
        answers, patch = timed(lambda f: preview(trees, base, f), batch)
        updated, step = timed(lambda f: local(trees, base[0], f), batch)
        # Give the existing NumPy plan its native input, prepared outside the timer.
        counted, full = timed(lambda g: plans["edge_first"](g)[1], [board(n, n, trees ^ f) for f in batch])
        assert answers == updated == counted
        saved = min(full, step) - patch
        crossover = f"{build / saved:.1f}" if saved > 0 else "never"
        print(f"{k:7} {patch:12.5f} {step:11.3f} {full:9.3f} {crossover:>14}")


if __name__ == "__main__":
    exhaustive()
    sampled()
    benchmark()
