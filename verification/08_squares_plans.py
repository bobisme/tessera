#!/usr/bin/env -S uv run --python 3.12
# /// script
# requires-python = ">=3.12"
# dependencies = ["numpy"]
# ///
"""Day 3 has a third plan, and the density of the grid decides which plan wins.

Claims under test (notes/brainstorm.md, "Comprehensions are sum-products"):

1. The comprehension that counts squares can be evaluated edge-first
   (enumerate pairs of trees, probe a bitmap for the other two corners) or
   offset-first (for each edge vector v, AND four shifted copies of the whole
   bitmap and count the bits). Both visit each square once, because the
   quadrant condition picks one edge per square.
2. Edge-first costs about n² probes for n trees. Offset-first costs about
   m²/2 passes over a bitmap of H×2W bits, m = min(H, W) - 1, whatever the
   density. The crossover is a density, and a planner can compute it from
   the tree count before running anything.
3. A full N×N grid contains N²(N² - 1)/12 squares, (N - 1)N(2N - 1)/6 of them
   axis-aligned, which gives a closed-form test with no reference solver.

Run:  uv run --python 3.12 verification/08_squares_plans.py
The puzzle answer is compared with the reference but never printed.
"""

from __future__ import annotations

import os
import random
import subprocess
import sys
import time
from pathlib import Path

import numpy as np

AOC = Path(os.environ.get("AOC_DIR", Path(__file__).resolve().parent / "../../aoc/2026")).resolve()

EXAMPLES = [  # published examples: (grid, axis-aligned squares or None, all squares or None)
    ("#.#.#/...../#.#.#/...../#.#.#", 5, None),
    ("#..#..#/......./......./#..#..#/......./......./#..#..#", None, 6),
    ("..#..../....#../.#....#/...#.../#....#./..#..../....#..", None, 6),
    ("#.###/.##.#/##.##/.#.#./.##.#", None, 5),
    ("/".join(["#######"] * 7), None, 196),
    ("#../.../..#", 0, 0),
]

Grid = list[str]


def brute(grid: Grid) -> tuple[int, int]:
    """Reference: every ordered pair of trees, set lookups for the other corners."""
    trees = {(r, c) for r, row in enumerate(grid) for c, ch in enumerate(row) if ch == "#"}
    aligned = total = 0
    for r1, c1 in trees:
        for r2, c2 in trees:
            dr, dc = r2 - r1, c2 - c1
            if dr >= 0 and dc > 0 and (r1 + dc, c1 - dr) in trees and (r2 + dc, c2 - dr) in trees:
                total += 1
                aligned += dr == 0
    return aligned, total


def edge_first(grid: Grid, tile: int = 256) -> tuple[int, int]:
    """Tiled pairs, bitmap probe for the third corner, fourth corner for survivors only."""
    h, w = len(grid), len(grid[0])
    cells = np.array([[ch == "#" for ch in row] for row in grid], dtype=bool)
    bitmap = np.zeros((h + w, h + w), dtype=bool)  # margins absorb off-board corners:
    bitmap[:h, h : h + w] = cells  # rows reach h+w-2, columns reach from -(h-1) to w-1
    rs, cs = np.nonzero(cells)
    rs, cs = rs.astype(np.int32), cs.astype(np.int32)
    aligned = total = 0
    for start in range(0, len(rs), tile):
        ar, ac = rs[start : start + tile, None], cs[start : start + tile, None]
        dr, dc = rs[None, :] - ar, cs[None, :] - ac
        i, j = np.nonzero((dr >= 0) & (dc > 0))
        dr, dc, ar, ac = dr[i, j], dc[i, j], ar[i, 0], ac[i, 0]
        keep = bitmap[ar + dc, ac - dr + h]  # a + rot(v)
        dr, dc, ar, ac = dr[keep], dc[keep], ar[keep], ac[keep]
        keep = bitmap[ar + dr + dc, ac + dc - dr + h]  # b + rot(v)
        total += int(keep.sum())
        aligned += int((dr[keep] == 0).sum())
    return aligned, total


def offset_first(grid: Grid) -> tuple[int, int]:
    """For each edge vector, AND four shifted copies of the bitmap and count bits."""
    h, w = len(grid), len(grid[0])
    stride = 2 * w  # the empty half-row keeps column offsets from wrapping into a neighbor
    board = 0
    for r, row in enumerate(grid):
        board |= int(row[::-1].replace("#", "1").replace(".", "0"), 2) << (r * stride)
    aligned = total = 0
    m = min(h, w) - 1
    for dr in range(0, m):
        for dc in range(1, m - dr + 1):
            hits = board & (board >> (dr * stride + dc))  # a and a + v
            if not hits:
                continue
            hits &= board >> (dc * stride - dr)  # a + rot(v)
            hits &= board >> ((dr + dc) * stride + dc - dr)  # a + v + rot(v)
            n = hits.bit_count()
            total += n
            if dr == 0:
                aligned += n
    return aligned, total


def random_grid(rng: random.Random, h: int, w: int, density: float) -> Grid:
    return ["".join("#" if rng.random() < density else "." for _ in range(w)) for _ in range(h)]


def timed(fn, grid: Grid, repeat: int = 3):
    best, result = float("inf"), (0, 0)
    for _ in range(repeat):
        t0 = time.perf_counter()
        result = fn(grid)
        best = min(best, time.perf_counter() - t0)
    return result, best * 1e3


def reference(script: str) -> dict[int, str]:
    """Run a reference solution; return {part: answer}. Never printed."""
    out = subprocess.run([sys.executable, "-B", script], cwd=AOC, capture_output=True, text=True, check=True).stdout
    return {int(f[2]): f[3] for f in (line.split("\t") for line in out.splitlines()) if len(f) >= 5}


def main():
    for text, want_aligned, want_total in EXAMPLES:
        grid = text.split("/")
        results = {fn.__name__: fn(grid) for fn in (brute, edge_first, offset_first)}
        assert len(set(results.values())) == 1, results
        aligned, total = results["brute"]
        assert want_aligned in (None, aligned) and want_total in (None, total), (text, aligned, total)
    print(f"published examples: all three plans agree on {len(EXAMPLES)} grids and match the stated counts")

    for n in range(1, 25):
        full = ["#" * n] * n
        want = ((n - 1) * n * (2 * n - 1) // 6, n * n * (n * n - 1) // 12)
        assert edge_first(full) == offset_first(full) == want, n
    print("full N×N grids, N = 1..24: both plans give (N-1)N(2N-1)/6 aligned and N²(N²-1)/12 in all")

    rng = random.Random(2026)
    cases = 0
    for _ in range(400):
        h, w = rng.randint(1, 12), rng.randint(1, 12)
        grid = random_grid(rng, h, w, rng.choice((0.1, 0.3, 0.6, 0.9)))
        assert brute(grid) == edge_first(grid) == offset_first(grid), grid
        cases += 1
    print(f"random grids up to 12×12, mixed densities: all three plans agree on {cases} grids")

    print("\ndensity sweep on 141×141 random grids (best of 3, ms)")
    print(f"  {'density':>8}{'trees':>8}{'pairs n²':>14}{'edge-first':>12}{'offset-first':>14}{'faster':>14}")
    cross = None
    prev = None
    for density in (0.005, 0.01, 0.02, 0.03, 0.05, 0.065, 0.08, 0.10, 0.15, 0.25, 0.50, 1.00):
        grid = random_grid(rng, 141, 141, density)
        trees = sum(row.count("#") for row in grid)
        (ra, ta), (rb, tb) = timed(edge_first, grid), timed(offset_first, grid)
        assert ra == rb
        faster = "edge-first" if ta < tb else "offset-first"
        if prev is not None and prev[1] == "edge-first" and faster == "offset-first" and cross is None:
            cross = (prev[0], density)
        prev = (density, faster)
        print(f"  {density:>8.3f}{trees:>8,}{trees * trees:>14,}{ta:>12.1f}{tb:>14.1f}{faster:>14}")
    if cross:
        print(f"  crossover between densities {cross[0]} and {cross[1]}")

    path = AOC / "2026-03.input"
    if path.exists():
        grid = [line for line in path.read_text().splitlines() if line]
        trees = sum(row.count("#") for row in grid)
        (ra, ta), (rb, tb) = timed(edge_first, grid, 5), timed(offset_first, grid, 5)
        ref = reference("2026-03.py")
        ok = ra == rb and ref.get(1) == str(ra[0]) and ref.get(2) == str(ra[1])
        print(f"\nreal input: {len(grid)}×{len(grid[0])}, {trees:,} trees, density {trees / (len(grid) * len(grid[0])):.3f}")
        print(f"  edge-first {ta:.1f} ms, offset-first {tb:.1f} ms, both match the reference: {ok}")
        m = min(len(grid), len(grid[0])) - 1
        print(f"  edge vectors tried by offset-first: {m * (m + 1) // 2:,}; ordered pairs seen by edge-first: {trees * trees:,}")
    else:
        print(f"\n(no input at {path}; skipping the real-input comparison)")


if __name__ == "__main__":
    main()
