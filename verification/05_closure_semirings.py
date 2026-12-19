#!/usr/bin/env -S uv run --python 3.12
# /// script
# requires-python = ">=3.12"
# ///
"""One elimination algorithm, several semirings (days 6, 7 and 12).

Claims under test (notes/brainstorm.md, "One elimination"):

1. Kleene's elimination computes A* = I + A + A^2 + ... over any closed
   semiring. The same twelve lines give all-pairs shortest paths over (min, +),
   reachability over (or, and), widest paths over (max, min), and the solution
   of x = Ax + b over the rationals with a* = 1/(1 - a).
2. The invariants differ and must stay visible. Over (min, +) with weights
   >= 0 the pivot a* is always the unit, so every elimination order works.
   Over a field a pivot can vanish even when the system is solvable.
3. Eliminating the interior of a block (a Schur complement) preserves all
   boundary-to-boundary answers. That is what makes day 12's recursive rooms
   tractable.

Run:  uv run --python 3.12 verification/05_closure_semirings.py
"""

from __future__ import annotations

import random
from dataclasses import dataclass
from fractions import Fraction
from typing import Any, Callable

INF = float("inf")


@dataclass(frozen=True)
class Semiring:
    name: str
    zero: Any
    one: Any
    add: Callable[[Any, Any], Any]
    mul: Callable[[Any, Any], Any]
    star: Callable[[Any], Any]


def _field_star(a):
    return 1 / (1 - a)  # ZeroDivisionError when a == 1: the pivot vanished


TROPICAL = Semiring("(min, +)", INF, 0, min, lambda a, b: a + b, lambda a: 0 if a >= 0 else -INF)
BOOLEAN = Semiring("(or, and)", False, True, lambda a, b: a or b, lambda a, b: a and b, lambda _: True)
WIDEST = Semiring("(max, min)", 0, INF, max, min, lambda _: INF)
RATIONAL = Semiring("(+, ×) over Q", Fraction(0), Fraction(1), lambda a, b: a + b, lambda a, b: a * b, _field_star)


def plus_closure(A, sr: Semiring):
    """A+ = A + A^2 + ...  Step k admits vertex k as an intermediate stop."""
    n = len(A)
    A = [row[:] for row in A]
    for k in range(n):
        s = sr.star(A[k][k])
        col = [A[i][k] for i in range(n)]
        row = A[k][:]
        for i in range(n):
            if col[i] == sr.zero:
                continue
            cs = sr.mul(col[i], s)
            Ai = A[i]
            for j in range(n):
                if row[j] != sr.zero:
                    Ai[j] = sr.add(Ai[j], sr.mul(cs, row[j]))
    return A


def star(A, sr: Semiring):
    P = plus_closure(A, sr)
    return [[sr.add(sr.one if i == j else sr.zero, P[i][j]) for j in range(len(A))] for i in range(len(A))]


def apply(M, v, sr: Semiring):
    out = []
    for row in M:
        acc = sr.zero
        for a, x in zip(row, v):
            acc = sr.add(acc, sr.mul(a, x))
        out.append(acc)
    return out


# ------------------------------------------------------------ references


def bellman_ford(W, src):
    n = len(W)
    d = [INF] * n
    d[src] = 0
    for _ in range(n):
        for u in range(n):
            for v in range(n):
                if d[u] + W[u][v] < d[v]:
                    d[v] = d[u] + W[u][v]
    return d


def reach(B, src):
    seen, todo = {src}, [src]
    while todo:
        u = todo.pop()
        for v, e in enumerate(B[u]):
            if e and v not in seen:
                seen.add(v)
                todo.append(v)
    return seen


def widest_brute(C, src):
    """Best bottleneck over all simple paths, by exhaustive search."""
    n = len(C)
    best: list[float] = [0] * n
    best[src] = INF

    def go(u, width, seen):
        for v in range(n):
            if C[u][v] and v not in seen:
                w = min(width, C[u][v])
                best[v] = max(best[v], w)
                go(v, w, seen | {v})

    go(src, INF, {src})
    return best


def gauss_solve(M, c):
    """Fraction Gauss-Jordan with row exchanges. None when M is singular."""
    n = len(M)
    aug = [[Fraction(v) for v in row] + [Fraction(c[i])] for i, row in enumerate(M)]
    for k in range(n):
        p = next((r for r in range(k, n) if aug[r][k] != 0), None)
        if p is None:
            return None
        aug[k], aug[p] = aug[p], aug[k]
        inv = 1 / aug[k][k]
        aug[k] = [v * inv for v in aug[k]]
        for r in range(n):
            if r != k and aug[r][k] != 0:
                f = aug[r][k]
                aug[r] = [a - f * b for a, b in zip(aug[r], aug[k])]
    return [row[n] for row in aug]


# ------------------------------------------------------------ tests


def test_path_semirings(rng, trials=600):
    for _ in range(trials):
        n = rng.randint(1, 8)
        dens = rng.random()
        W = [[rng.randint(0, 9) if rng.random() < dens else INF for _ in range(n)] for _ in range(n)]
        S = star(W, TROPICAL)
        for s in range(n):
            assert S[s] == bellman_ford(W, s)
        B = [[w != INF for w in row] for row in W]
        R = star(B, BOOLEAN)
        for s in range(n):
            assert {v for v in range(n) if R[s][v]} == reach(B, s)
    for _ in range(trials // 3):
        n = rng.randint(1, 6)
        C = [[rng.randint(1, 9) if rng.random() < 0.5 else 0 for _ in range(n)] for _ in range(n)]
        S = star(C, WIDEST)
        for s in range(n):
            assert S[s] == widest_brute(C, s)
    print(f"(min, +) and (or, and): {trials} random graphs agree with Bellman-Ford and graph search")
    print(f"(max, min): {trials // 3} random graphs agree with exhaustive path search")


def test_field(rng, trials=20_000):
    agree = singular = vanished = 0
    witness = None
    for _ in range(trials):
        n = rng.randint(1, 5)
        M = [[rng.randint(-3, 3) for _ in range(n)] for _ in range(n)]
        c = [rng.randint(-9, 9) for _ in range(n)]
        want = gauss_solve(M, c)
        if want is None:
            singular += 1
            continue
        A = [[Fraction((1 if i == j else 0) - M[i][j]) for j in range(n)] for i in range(n)]
        try:
            got = apply(star(A, RATIONAL), [Fraction(v) for v in c], RATIONAL)
        except ZeroDivisionError:
            vanished += 1
            if witness is None or n < len(witness):
                witness = M
            continue
        assert got == want
        agree += 1
    solvable = trials - singular
    print(f"Q: {agree:,} of {solvable:,} solvable systems solved by the same closure and equal to Gauss-Jordan")
    print(f"Q: {vanished:,} solvable systems ({100 * vanished / solvable:.1f}%) hit a zero pivot without row exchanges, e.g. M = {witness}")


def test_schur(rng, trials=400):
    """Boundary answers survive elimination of the interior, in every semiring."""
    for _ in range(trials):
        n = rng.randint(2, 9)
        nb = rng.randint(1, n - 1)  # vertices 0..nb-1 are the boundary
        W = [[rng.randint(0, 9) if rng.random() < 0.5 else INF for _ in range(n)] for _ in range(n)]
        full = plus_closure(W, TROPICAL)
        Bset, Iset = range(nb), range(nb, n)
        Sii = star([[W[i][j] for j in Iset] for i in Iset], TROPICAL)
        ni = n - nb
        schur = [
            [min(W[a][b], min((W[a][nb + i] + Sii[i][j] + W[nb + j][b] for i in range(ni) for j in range(ni)), default=INF)) for b in Bset]
            for a in Bset
        ]
        small = plus_closure(schur, TROPICAL)
        assert all(small[a][b] == full[a][b] for a in Bset for b in Bset)
    print(f"Schur complement: {trials} random graphs, boundary distances unchanged after eliminating the interior")


# ------------------------------------------------------------ puzzle examples

DAY6 = "7-8\n6-9,8\n1-4,6\n5-7,6,2\n9-2,4\n3-1\n8-3"
DAY7 = """A is at 10606,13707
B is +17,-161 from A
C is -91,+60 from D
E is at 10379,13888
G is +0,-0 from H
SHOVEL is between F and C
F is at 9960,13817
D is between E and B"""


def day6_example():
    edges = set()
    for line in DAY6.splitlines():
        a, rest = line.split("-")
        for b in rest.split(","):
            edges |= {(int(a), int(b)), (int(b), int(a))}
    verts = sorted({u for u, _ in edges})
    idx = {v: i for i, v in enumerate(verts)}
    W = [[INF] * len(verts) for _ in verts]
    for u, v in edges:
        W[idx[u]][idx[v]] = 1
    degree = {v: sum(1 for u, _ in edges if u == v) for v in verts}
    d0 = [0 if degree[v] < 4 else INF for v in verts]
    dist = apply(star(W, TROPICAL), d0, TROPICAL)
    center = max(verts, key=lambda v: dist[idx[v]])
    assert center == 6
    print(f"day 6 example: distance(G, boundary) = A* ⊗ d0 over (min, +); center = {center}")


def day7_example():
    defs: dict[str, tuple[dict[str, Fraction], tuple[int, int]]] = {}
    for line in DAY7.splitlines():
        w = line.split()
        if "at" in w:
            x, y = map(int, w[3].split(","))
            defs[w[0]] = ({}, (x, y))
        elif "from" in w:
            x, y = map(int, w[2].split(","))
            defs[w[0]] = ({w[4]: Fraction(1)}, (x, y))
        else:
            defs[w[0]] = ({w[3]: Fraction(1, 2), w[5]: Fraction(1, 2)}, (0, 0))
    # Demand: keep only what SHOVEL depends on. G = H is an unrelated free pair.
    cone, todo = set(), ["SHOVEL"]
    while todo:
        v = todo.pop()
        if v not in cone:
            cone.add(v)
            todo += list(defs[v][0])
    names = sorted(cone)
    A = [[defs[u][0].get(v, Fraction(0)) for v in names] for u in names]
    S = star(A, RATIONAL)  # one elimination, shared by both coordinates
    xs = apply(S, [Fraction(defs[u][1][0]) for u in names], RATIONAL)
    ys = apply(S, [Fraction(defs[u][1][1]) for u in names], RATIONAL)
    i = names.index("SHOVEL")
    assert (xs[i], ys[i]) == (10185, 13797)
    print(f"day 7 example: SHOVEL = ({xs[i]}, {ys[i]}) from one A* over Q, reused for both coordinates")
    try:
        star([[Fraction(1)]], RATIONAL)  # the equation H = H
    except ZeroDivisionError:
        print("day 7 example: the free variable H shows up as the vanished pivot 1/(1 - 1)")


if __name__ == "__main__":
    rng = random.Random(2026)
    test_path_semirings(rng)
    test_field(rng)
    test_schur(rng)
    day6_example()
    day7_example()
