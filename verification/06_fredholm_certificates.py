#!/usr/bin/env -S uv run --python 3.12
# /// script
# requires-python = ">=3.12"
# dependencies = ["numpy"]
# ///
"""Checkable witnesses for "solve these linear constraints for one variable" (day 7).

Claims under test (notes/brainstorm.md, "Check results, not plans"):

1. Every outcome has a witness, and exactly one kind of witness exists:
     unique        x with Ax = b, and y with yᵀA = e_t      (x_t = yᵀb in every solution)
     not unique    x with Ax = b, and z with Az = 0, z_t ≠ 0
     inconsistent  y with yᵀA = 0 and yᵀb ≠ 0
2. A checker that never eliminates anything validates a witness with one
   sparse pass over A in exact arithmetic. It rejects corrupted witnesses.
3. The producer is therefore untrusted. An exact sparse eliminator and a
   floating-point solver whose output is rounded to rationals both feed the
   same checker.

Run:  uv run --python 3.12 verification/06_fredholm_certificates.py
Real puzzle answers are compared with the reference solutions but never printed.
"""

from __future__ import annotations

import os
import random
import subprocess
import sys
import time
from fractions import Fraction
from pathlib import Path
from typing import Any

AOC = Path(os.environ.get("AOC_DIR", Path(__file__).resolve().parent / "../../aoc/2026")).resolve()
Row = dict  # column -> Fraction, zeros never stored

# ------------------------------------------------------------ producer (untrusted)


def axpy(dst: Row, f: Fraction, src: Row) -> None:
    """dst += f * src, dropping zeros."""
    for k, v in src.items():
        nv = dst.get(k, 0) + f * v
        if nv:
            dst[k] = nv
        else:
            dst.pop(k, None)


def eliminate(rows: list[Row], rhs: list[list[Fraction]]):
    """Reduced row echelon form that remembers how each row was combined."""
    nrhs = len(rhs[0]) if rhs else 0
    pivots: dict[int, tuple[Row, list[Fraction], Row]] = {}
    zero_rows: list[tuple[list[Fraction], Row]] = []
    for i, (r0, b0) in enumerate(zip(rows, rhs)):
        r, b, combo = dict(r0), list(b0), {i: Fraction(1)}
        for col in [c for c in r if c in pivots]:
            f = r[col]
            pr, pb, pc = pivots[col]
            axpy(r, -f, pr)
            b = [x - f * y for x, y in zip(b, pb)]
            axpy(combo, -f, pc)
        if not r:
            zero_rows.append((b, combo))
            continue
        p = min(r)  # any pivot is valid; this one is deterministic
        inv = 1 / r[p]
        r = {k: v * inv for k, v in r.items()}
        b = [x * inv for x in b]
        combo = {k: v * inv for k, v in combo.items()}
        for qr, qb, qc in pivots.values():
            if p in qr:
                f = qr[p]
                axpy(qr, -f, r)
                qb[:] = [x - f * y for x, y in zip(qb, b)]
                axpy(qc, -f, combo)
        pivots[p] = (r, b, combo)
    return pivots, zero_rows, nrhs


def witness(rows, rhs, target):
    pivots, zero_rows, nrhs = eliminate(rows, rhs)
    for b, combo in zero_rows:
        if any(b):
            return {"kind": "inconsistent", "y": combo}
    x = [{p: pb[k] for p, (_, pb, _) in pivots.items() if pb[k]} for k in range(nrhs)]
    if target in pivots and len(pivots[target][0]) == 1:
        return {"kind": "unique", "x": x, "y": pivots[target][2]}
    free = target if target not in pivots else next(c for c in pivots[target][0] if c != target)
    z = {free: Fraction(1)}
    for p, (pr, _, _) in pivots.items():
        if free in pr:
            z[p] = -pr[free]
    return {"kind": "not unique", "x": x, "z": z}


# ------------------------------------------------------------ checker (trusted, ~20 lines)


def check(rows: list[Row], rhs: list[list[Fraction]], target: int, w: dict):
    """Return the verdict the witness proves, or None. No elimination happens here."""

    def combine(y):  # yᵀA and yᵀb
        acc: Row = {}
        b = [Fraction(0)] * (len(rhs[0]) if rhs else 0)
        for i, f in y.items():
            axpy(acc, f, rows[i])
            b = [u + f * v for u, v in zip(b, rhs[i])]
        return acc, b

    def dot(row, vec):
        return sum(v * vec.get(k, 0) for k, v in row.items())

    if w["kind"] == "inconsistent":
        acc, b = combine(w["y"])
        return ("inconsistent", None) if not acc and any(b) else None
    for k, xk in enumerate(w["x"]):
        if any(dot(row, xk) != b[k] for row, b in zip(rows, rhs)):
            return None
    if w["kind"] == "unique":
        acc, b = combine(w["y"])
        value = [xk.get(target, Fraction(0)) for xk in w["x"]]
        return ("unique", value) if acc == {target: 1} and b == value else None
    if w["kind"] == "not unique":
        z = w["z"]
        return ("not unique", None) if z.get(target, 0) != 0 and all(dot(row, z) == 0 for row in rows) else None
    return None


# ------------------------------------------------------------ independent ground truth


def rank(matrix: list[list[Fraction]]) -> int:
    m = [row[:] for row in matrix]
    r = 0
    for c in range(len(m[0]) if m else 0):
        p = next((i for i in range(r, len(m)) if m[i][c] != 0), None)
        if p is None:
            continue
        m[r], m[p] = m[p], m[r]
        for i in range(len(m)):
            if i != r and m[i][c] != 0:
                f = m[i][c] / m[r][c]
                m[i] = [a - f * b for a, b in zip(m[i], m[r])]
        r += 1
    return r


def truth(rows, rhs, target, n):
    A = [[Fraction(r.get(j, 0)) for j in range(n)] for r in rows]
    Ab = [a + list(b) for a, b in zip(A, rhs)]
    if rank(A) != rank(Ab):
        return "inconsistent"
    e = [[Fraction(int(j == target)) for j in range(n)]]
    return "unique" if rank(A + e) == rank(A) else "not unique"


def property_tests(trials=20_000):
    rng = random.Random(7)
    seen = {"unique": 0, "not unique": 0, "inconsistent": 0}
    mutants = killed = 0
    for _ in range(trials):
        n, m = rng.randint(1, 6), rng.randint(1, 8)
        rows = []
        for _ in range(m):
            cols = rng.sample(range(n), rng.randint(1, min(3, n)))
            rows.append({c: Fraction(rng.choice((-2, -1, 1, 2))) for c in cols})
        if rng.random() < 0.7:  # mostly consistent systems
            x0 = [rng.randint(-5, 5) for _ in range(n)]
            rhs = [[Fraction(sum(v * x0[c] for c, v in r.items()))] for r in rows]
        else:
            rhs = [[Fraction(rng.randint(-5, 5))] for _ in rows]
        t = rng.randrange(n)
        w = witness(rows, rhs, t)
        verdict = check(rows, rhs, t, w)
        assert verdict is not None and verdict[0] == truth(rows, rhs, t, n) == w["kind"]
        seen[verdict[0]] += 1
        # Corrupt one entry of the witness. The checker must notice.
        used_cols = sorted({c for r in rows for c in r})
        bad: dict[str, Any] = {k: [dict(d) for d in v] if k == "x" else dict(v) if k != "kind" else v for k, v in w.items()}
        field = rng.choice([k for k in bad if k != "kind"])
        vec: dict = bad[field][0] if field == "x" else bad[field]
        key = rng.randrange(m) if field == "y" else rng.choice(used_cols)
        vec[key] = vec.get(key, 0) + 1
        if not vec[key]:
            del vec[key]
        mutants += 1
        killed += check(rows, rhs, t, bad) is None
    print(f"{trials:,} random systems: witness kind == independent rank computation == checker verdict")
    print(f"  outcomes: {seen}")
    print(f"  corrupted witnesses rejected: {killed:,} of {mutants:,}")
    assert killed == mutants


# ------------------------------------------------------------ day 7

EXAMPLE = """A is at 10606,13707
B is +17,-161 from A
C is -91,+60 from D
E is at 10379,13888
G is +0,-0 from H
SHOVEL is between F and C
F is at 9960,13817
D is between E and B"""


def parse(text):
    ids: dict[str, int] = {}
    rows, rhs = [], []

    def var(name):
        return ids.setdefault(name, len(ids))

    for line in text.splitlines():
        w = line.split()
        if w[2] == "at":
            x, y = map(int, w[3].split(","))
            row = {var(w[0]): 1}
        elif w[-2] == "from":
            x, y = map(int, w[2].split(","))
            row = {var(w[0]): 1}
            axpy(row, Fraction(-1), {var(w[4]): Fraction(1)})
        else:  # "V is between P and Q"  ->  2V - P - Q = 0
            x = y = 0
            row = {var(w[0]): 2}
            axpy(row, Fraction(-1), {var(w[3]): Fraction(1)})
            axpy(row, Fraction(-1), {var(w[5]): Fraction(1)})
        rows.append({k: Fraction(v) for k, v in row.items()})
        rhs.append([Fraction(x), Fraction(y)])
    return ids, rows, rhs


def fmt(value):
    return ",".join(str(v.numerator) if v.denominator == 1 else str(v) for v in value)


def float_producer(rows, rhs, target, n):
    """Untrusted: least squares in floating point, then round to rationals."""
    import numpy as np

    A = np.zeros((len(rows), n))
    for i, r in enumerate(rows):
        for c, v in r.items():
            A[i, c] = float(v)
    B = np.array([[float(v) for v in b] for b in rhs])
    X = np.linalg.lstsq(A, B, rcond=None)[0]
    e = np.zeros(n)
    e[target] = 1.0
    y = np.linalg.lstsq(A.T, e, rcond=None)[0]

    def rat(v):
        return Fraction(float(v)).limit_denominator(1 << 20)

    x = [{j: rat(X[j, k]) for j in range(n) if abs(X[j, k]) > 1e-9} for k in range(B.shape[1])]
    yq = {i: rat(v) for i, v in enumerate(y) if abs(v) > 1e-9}
    return {"kind": "unique", "x": x, "y": yq}


def day7():
    ids, rows, rhs = parse(EXAMPLE)
    w = witness(rows, rhs, ids["SHOVEL"])
    verdict = check(rows, rhs, ids["SHOVEL"], w)
    assert verdict == ("unique", [10185, 13797])
    names = {v: k for k, v in ids.items()}
    lines = EXAMPLE.splitlines()
    print("example, SHOVEL: unique, checker accepts. The dual witness y names the lines that fix it:")
    for i, f in sorted(w["y"].items()):
        print(f"    {str(f):>5} × [{lines[i]}]")
    for free in ("G", "H"):
        wf = witness(rows, rhs, ids[free])
        assert check(rows, rhs, ids[free], wf) == ("not unique", None)
        print(f"example, {free}: not unique, checker accepts null vector over {{{', '.join(sorted(names[k] for k in wf['z']))}}}")
    bad_rows, bad_rhs = rows + [{ids["A"]: Fraction(1)}], rhs + [[Fraction(0), Fraction(0)]]
    wi = witness(bad_rows, bad_rhs, ids["SHOVEL"])
    assert check(bad_rows, bad_rhs, ids["SHOVEL"], wi) == ("inconsistent", None)
    print(f"example plus 'A is at 0,0': inconsistent, checker accepts a combination of {len(wi['y'])} lines summing to 0 = nonzero")

    path = AOC / "2026-07.input"
    if not path.exists():
        return
    ids, rows, rhs = parse(path.read_text())
    nnz = sum(len(r) for r in rows)
    out = subprocess.run([sys.executable, "-B", "2026-07.py"], cwd=AOC, capture_output=True, text=True, check=True).stdout
    ref = {int(f[2]): f[3] for f in (line.split("\t") for line in out.splitlines()) if len(f) >= 5}
    print(f"real input: {len(rows)} equations, {len(ids)} points, {nnz} nonzeros, two right-hand sides")
    for part, name in ((1, "SHOVEL"), (2, "X")):
        t = ids[name]
        t0 = time.perf_counter()
        w = witness(rows, rhs, t)
        t1 = time.perf_counter()
        verdict = check(rows, rhs, t, w)
        t2 = time.perf_counter()
        assert verdict is not None
        same = verdict[1] is not None and fmt(verdict[1]) == ref.get(part)
        print(f"  {name}: {verdict[0]}; exact eliminate {1e3 * (t1 - t0):.0f} ms, check {1e3 * (t2 - t1):.1f} ms; "
              f"y uses {len(w.get('y', {}))} of {len(rows)} lines; matches reference: {same}")
        t0 = time.perf_counter()
        wf = float_producer(rows, rhs, t, len(ids))
        t1 = time.perf_counter()
        vf = check(rows, rhs, t, wf)
        print(f"  {name}: float64 least squares rounded to rationals, {1e3 * (t1 - t0):.0f} ms; "
              f"y has {len(wf['y'])} nonzeros; checker {'accepts, same value: ' + str(vf == verdict) if vf else 'REJECTS'}")


if __name__ == "__main__":
    property_tests()
    day7()
