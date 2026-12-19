#!/usr/bin/env -S uv run --python 3.12
# /// script
# requires-python = ">=3.12"
# ///
"""Backward evaluation on sets of integers (days 8 and 11).

Claims under test (notes/brainstorm.md, "Run it backward on sets"):

1. Day 8. The character at position p of the self-referential sequence can be
   found by tracing its index backward through the block structure. The number
   of hops grows like log log p, and nothing is materialized.
2. Day 11. "How many inputs produce this output?" is a preimage query. For a
   program made of guarded unit-slope affine steps, the preimage of a finite
   union of integer intervals is again a finite union of intervals, so the
   backward evaluation is exact.

Both parts use one object: a finite union of closed integer intervals, pulled
back through a piecewise unit-slope affine map.

Run:  uv run --python 3.12 verification/03_backward_sets.py
Real puzzle answers are compared with the reference solutions but never printed.
"""

from __future__ import annotations

import os
import random
import subprocess
import sys
from math import isqrt, log2
from pathlib import Path

AOC = Path(os.environ.get("AOC_DIR", Path(__file__).resolve().parent / "../../aoc/2026")).resolve()
INF = float("inf")

# ---------------------------------------------------------------- interval sets


def norm(ivs):
    """Sort and merge closed integer intervals; touching intervals merge."""
    out: list[list] = []
    for lo, hi in sorted(iv for iv in ivs if iv[0] <= iv[1]):
        if out and lo <= out[-1][1] + 1:
            if hi > out[-1][1]:
                out[-1][1] = hi
        else:
            out.append([lo, hi])
    return [tuple(iv) for iv in out]


def clip(ivs, lo, hi):
    return [(max(a, lo), min(b, hi)) for a, b in ivs if max(a, lo) <= min(b, hi)]


def size(ivs):
    return sum(b - a + 1 for a, b in ivs)


# ---------------------------------------------------------------- day 8


def block_of(q: int, s: int) -> int:
    """Block n >= 1 holding position q >= s (0-based), for seed length s."""
    return (1 + isqrt(1 + 8 * (q - s))) // 2


def block_bounds(n: int, s: int) -> tuple[int, int]:
    return s + n * (n - 1) // 2, s + n * (n + 1) // 2 - 1


def back(q: int, s: int) -> int:
    """Block n is the reverse of positions n-1 .. 2n-2. One backward hop."""
    n = block_of(q, s)
    return 2 * n - 2 - (q - (s + n * (n - 1) // 2))


def trace(q: int, s: int) -> tuple[int, int]:
    """Seed index that position q copies, and the number of hops taken."""
    hops = 0
    while q >= s:
        q = back(q, s)
        hops += 1
    return q, hops


def materialize(seed: str, length: int) -> str:
    out, n = seed, 1
    while len(out) < length:
        out += out[n - 1 : 2 * n - 1][::-1]
        n += 1
    return out


def pull_interval(a: int, b: int, s: int):
    """Preimage side of `back`: the positions that [a, b] (all >= s) read from."""
    out = []
    n = block_of(a, s)
    while True:
        lo, hi = block_bounds(n, s)
        x, y = max(a, lo), min(b, hi)
        out.append((back(y, s), back(x, s)))  # back is decreasing inside a block
        if hi >= b:
            return out
        n += 1


def demand_levels(p: int, length: int, s: int):
    """Demand set per round: which positions must be known to print the slice."""
    demand = [(p, p + length - 1)]
    levels = [demand]
    while any(hi >= s for _, hi in demand):
        nxt = clip(demand, 0, s - 1)
        for a, b in demand:
            if b >= s:
                nxt += pull_interval(max(a, s), b, s)
        demand = norm(nxt)
        levels.append(demand)
    return levels


def day8():
    print("== Day 8: backward index tracing ==")
    # 1. Tracing equals materializing, for every position below a bound.
    checked = 0
    for s in range(2, 9):
        seed = "".join(chr(ord("a") + i) for i in range(s))
        text = materialize(seed, 60_000)
        for q in range(60_000):
            assert text[q] == seed[trace(q, s)[0]], (s, q)
        checked += 60_000
    print(f"trace == materialize on {checked:,} positions (seed lengths 2..8)")

    # 2. Hop growth. max over 2,000 consecutive positions starting at p.
    print("hops needed to reach the seed (seed length 5):")
    print(f"  {'p':>8} {'max hops':>9} {'log2 log2 p':>12}")
    for e in (3, 6, 9, 14, 18, 30, 60, 100, 1000):
        p = 10**e
        worst = max(trace(q, 5)[1] for q in range(p, p + 2000))
        print(f"  {'1e' + str(e):>8} {worst:>9} {log2(e * log2(10)):>12.2f}")

    # 3. Demand sets for a long slice far out: how much of the past is needed?
    print("demand sets for a 1,000,000-character slice at offset 1e14 (seed length 5):")
    print(f"  {'round':>5} {'positions':>12} {'intervals':>10} {'largest position':>22}")
    for i, lv in enumerate(demand_levels(10**14, 10**6, 5)):
        print(f"  {i:>5} {size(lv):>12,} {len(lv):>10} {lv[-1][1]:>22,}")

    # 4. The real input, compared with the reference without printing either.
    inp = AOC / "2026-08.input"
    if inp.exists():
        lines = inp.read_text().splitlines()
        seed = lines[0].split(": ")[1]
        start = int(lines[1].split(": ")[1])
        length = int(lines[2].split(": ")[1])
        s = len(seed)
        part1 = "".join(seed[trace(q, s)[0]] for q in range(start - 1, start - 1 + length))
        big = start - 1 + 10**14
        hops = [trace(q, s)[1] for q in range(big, big + length)]
        part2 = "".join(seed[trace(q, s)[0]] for q in range(big, big + length))
        ref = reference("2026-08.py")
        print(f"real input: seed length {s}, slice length {length}, hops at 1e14 offset: {min(hops)}..{max(hops)}")
        print(f"real input matches reference: part 1 {ref.get(1) == part1}, part 2 {ref.get(2) == part2}")


# ---------------------------------------------------------------- day 11


def parse_program(lines):
    """Each step: (slope, offset, guard) with guard None | ('<', c) | ('>', c)."""
    prog = []
    for line in lines:
        parts = line.replace("acc = ", "", 1).split()
        a, op, b = parts[:3]
        guard = (parts[-2], int(parts[-1])) if len(parts) > 3 else None
        assert (a == "acc") != (b == "acc"), line
        if op == "+":
            slope, offset = 1, int(b if a == "acc" else a)
        elif a == "acc":
            slope, offset = 1, -int(b)
        else:
            slope, offset = -1, int(a)
        prog.append((slope, offset, guard))
    return prog


def run(prog, x):
    for slope, offset, guard in prog:
        if guard is None or (guard[0] == "<" and x < guard[1]) or (guard[0] == ">" and x > guard[1]):
            x = slope * x + offset
    return x


def preimage_step(step, ivs):
    """{x : step(x) in S}.  S and the result are interval unions."""
    slope, offset, guard = step
    # g(x) = slope*x + offset is a bijection of Z; its preimage of [a, b]:
    taken = [(a - offset, b - offset) if slope == 1 else (offset - b, offset - a) for a, b in ivs]
    if guard is None:
        return norm(taken)
    op, c = guard
    when, otherwise = ((-INF, c - 1), (c, INF)) if op == "<" else ((c + 1, INF), (-INF, c))
    return norm(clip(taken, *when) + clip(ivs, *otherwise))


def preimage(prog, ivs):
    peak = len(ivs)
    for step in reversed(prog):
        ivs = preimage_step(step, ivs)
        peak = max(peak, len(ivs))
    return ivs, peak


EXAMPLE_11 = """\
acc = acc + 48 if acc < 460
acc = 1538 - acc
acc = 2109 - acc if acc > 1055
acc = acc + 513
acc = acc + -8 if acc > 1554
acc = 3937 - acc
acc = 4773 - acc if acc > 2385
acc = acc + 1 if acc > 2380
acc = 4765 - acc if acc < 2382
acc = acc + -1 if acc < 2384
acc = 4769 - acc if acc < 2385
acc = acc + -359
""".splitlines()


def day11():
    print("\n== Day 11: preimage of a point through a guarded affine program ==")
    prog = parse_program(EXAMPLE_11)
    ivs, peak = preimage(prog, [(2026, 2026)])
    assert size(ivs) == 40, size(ivs)  # the published example
    brute = [x for x in range(-20_000, 20_000) if run(prog, x) == 2026]
    assert brute == [x for a, b in ivs for x in range(a, b + 1)]
    print(f"example: 40 inputs in {len(ivs)} intervals (peak {peak}); equals forward brute force")

    # Random programs: the pulled-back set equals the brute-force preimage.
    rng = random.Random(2026)
    trials = 2000
    for _ in range(trials):
        steps = []
        for _ in range(rng.randint(1, 12)):
            guard = None if rng.random() < 0.3 else (rng.choice("<>"), rng.randint(-60, 60))
            steps.append((rng.choice((1, -1)), rng.randint(-40, 40), guard))
        target = rng.randint(-80, 80)
        got, _ = preimage(steps, [(target, target)])
        window = range(-2000, 2001)  # 12 steps of |offset| <= 40 cannot reach +-80 from outside it
        want = [x for x in window if run(steps, x) == target]
        assert [x for a, b in got for x in range(a, b + 1)] == want, (steps, target)
    print(f"{trials} random programs: interval preimage == brute-force preimage")

    inp = AOC / "2026-11.input"
    if inp.exists():
        prog = parse_program(inp.read_text().splitlines())
        ivs, peak = preimage(prog, [(2026, 2026)])
        ref = reference("2026-11.py")
        print(f"real input: {len(prog)} steps, final set has {len(ivs)} intervals, peak {peak}")
        print(f"real input matches reference: part 1 {ref.get(1) == str(run(prog, 2026))}, part 2 {ref.get(2) == str(size(ivs))}")


def reference(script: str) -> dict[int, str]:
    """Run a reference solution; return {part: answer}. Never printed."""
    out = subprocess.run([sys.executable, "-B", script], cwd=AOC, capture_output=True, text=True, check=True).stdout
    return {int(f[2]): f[3] for f in (line.split("\t") for line in out.splitlines()) if len(f) >= 5}


if __name__ == "__main__":
    day8()
    day11()
