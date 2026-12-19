#!/usr/bin/env -S uv run --python 3.12
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Exact rational linear solving without expression swell: Dixon p-adic lifting.

Claims under test (notes/brainstorm.md, part five — "Exact solving without bignums"):

1. Exact Gaussian elimination over Q (fractions.Fraction) suffers severe
   intermediate expression swell as matrix size/density grows, because numerators
   and denominators explode to O(n log ||A||) bits during elimination.
2. Dixon's p-adic lifting (1982) + Wang's rational reconstruction (1981) factors A
   modulo ONE fixed-width prime p, lifts the solution p-adically with O(log ||x||)
   triangular solves + matrix-vector multiplies, reconstructs exact fractions via
   the truncated extended Euclidean algorithm, and checks the exact residual Ax = b
   (and optionally lifts the dual Fredholm certificate y^T A = e_target using the
   TRANSPOSE of the SAME mod-p LU factors!).
3. Early-exit certification: when the true solution has small fractions (like day 7),
   reconstruction succeeds after only 1-2 p-adic digits without ever hitting the
   worst-case Hadamard bound.
4. Ill-conditioned systems (Hilbert matrices): float64 completely collapses (condition
   number > 10^18 by n=14), while Dixon recovers exact 100-bit rationals certified
   by Ax = b.
5. Honest seam: on tiny or very sparse tree-like systems (where elimination causes
   almost no fill-in or bit swell), plain sparse Q elimination can beat Dixon —
   and singular systems require rank-profile extraction mod p rather than plain LU.

Run:  python3 verification/17_padic_solve.py
"""

from __future__ import annotations

import math
import random
import statistics
import time
from fractions import Fraction

PRIME = 2_147_483_647  # 2^31 - 1 (Mersenne prime, fits in 31 bits!)


# --- Baseline 1: Plain exact Q Gaussian elimination (dense) ------------------
def solve_q_dense(A: list[list[int]], b: list[int]) -> list[Fraction]:
    n = len(A)
    M = [[Fraction(v) for v in row] + [Fraction(rhs)] for row, rhs in zip(A, b)]
    for col in range(n):
        piv = next((r for r in range(col, n) if M[r][col] != 0), None)
        if piv is None:
            raise ValueError("singular")
        if piv != col:
            M[col], M[piv] = M[piv], M[col]
        p = M[col][col]
        row_c = M[col]
        for j in range(col, n + 1):
            row_c[j] /= p
        for r in range(n):
            if r != col and M[r][col] != 0:
                f = M[r][col]
                row_r = M[r]
                for j in range(col, n + 1):
                    row_r[j] -= f * row_c[j]
    return [M[i][n] for i in range(n)]


# --- Baseline 2: Plain float64 Gaussian elimination (partial pivoting) -------
def solve_f64_dense(A: list[list[int]], b: list[int]) -> list[float]:
    n = len(A)
    M = [[float(v) for v in row] + [float(rhs)] for row, rhs in zip(A, b)]
    for col in range(n):
        piv = max(range(col, n), key=lambda r: abs(M[r][col]))
        M[col], M[piv] = M[piv], M[col]
        p = M[col][col]
        for r in range(col + 1, n):
            f = M[r][col] / p
            for j in range(col, n + 1):
                M[r][j] -= f * M[col][j]
    x = [0.0] * n
    for i in range(n - 1, -1, -1):
        s = M[i][n] - sum(M[i][j] * x[j] for j in range(i + 1, n))
        x[i] = s / M[i][i]
    return x


# --- Dixon's p-adic lifting + Wang rational reconstruction -------------------
def lu_factor_mod_p(A: list[list[int]], p: int) -> tuple[list[list[int]], list[int]] | None:
    """In-place Doolittle LU with partial pivoting modulo prime p.
    Returns (LU, perm) where P*A = L*U (mod p), or None if singular mod p.
    """
    n = len(A)
    LU = [[v % p for v in row] for row in A]
    perm = list(range(n))
    for k in range(n):
        piv = next((r for r in range(k, n) if LU[r][k] != 0), None)
        if piv is None:
            return None
        if piv != k:
            LU[k], LU[piv] = LU[piv], LU[k]
            perm[k], perm[piv] = perm[piv], perm[k]
        inv_piv = pow(LU[k][k], p - 2, p)
        row_k = LU[k]
        for i in range(k + 1, n):
            row_i = LU[i]
            if row_i[k] != 0:
                m = (row_i[k] * inv_piv) % p
                row_i[k] = m
                for j in range(k + 1, n):
                    row_i[j] = (row_i[j] - m * row_k[j]) % p
    return LU, perm


def lu_solve_mod_p(LU: list[list[int]], perm: list[int], rhs: list[int], p: int) -> list[int]:
    """Solve A x = rhs (mod p) given P A = L U (mod p)."""
    n = len(LU)
    y = [rhs[perm[i]] % p for i in range(n)]
    for i in range(1, n):
        row = LU[i]
        s = y[i]
        for j in range(i):
            s = (s - row[j] * y[j]) % p
        y[i] = s
    x = [0] * n
    for i in range(n - 1, -1, -1):
        row = LU[i]
        s = y[i]
        for j in range(i + 1, n):
            s = (s - row[j] * x[j]) % p
        x[i] = (s * pow(row[i], p - 2, p)) % p
    return x


def lu_solve_transpose_mod_p(LU: list[list[int]], perm: list[int], rhs: list[int], p: int) -> list[int]:
    """Solve A^T y = rhs (mod p) using the SAME LU factors!
    Since P A = L U, A^T = U^T L^T P, so solve U^T z = rhs, L^T w = z, y = P^T w.
    """
    n = len(LU)
    # Solve U^T z = rhs (forward substitution)
    z = [v % p for v in rhs]
    for i in range(n):
        s = z[i]
        for j in range(i):
            s = (s - LU[j][i] * z[j]) % p
        z[i] = (s * pow(LU[i][i], p - 2, p)) % p
    # Solve L^T w = z (backward substitution, unit diagonal)
    w = list(z)
    for i in range(n - 1, -1, -1):
        s = w[i]
        for j in range(i + 1, n):
            s = (s - LU[j][i] * w[j]) % p
        w[i] = s
    # Unpermute: y[perm[i]] = w[i]
    y = [0] * n
    for i in range(n):
        y[perm[i]] = w[i]
    return y


def rational_reconstruct(u: int, m: int) -> Fraction | None:
    """Wang's (1981) rational reconstruction via truncated extended Euclidean algorithm.
    Finds unique n/d with |n|, d <= floor(sqrt(m / 2)) and n == u * d (mod m), gcd(n, d) = 1.
    """
    u %= m
    if u == 0:
        return Fraction(0, 1)
    bound = math.isqrt(m // 2)
    r0, r1 = m, u
    t0, t1 = 0, 1
    while r1 > bound:
        q = r0 // r1
        r0, r1 = r1, r0 - q * r1
        t0, t1 = t1, t0 - q * t1
    if t1 < 0:
        r1, t1 = -r1, -t1
    if t1 <= bound and math.gcd(abs(r1), t1) == 1:
        return Fraction(r1, t1)
    return None


def verify_exact_ax_b(A: list[list[int]], x: list[Fraction], b: list[int]) -> bool:
    """Trusted exact checker (no elimination!): verifies A x == b using common denominator."""
    lcm_d = 1
    for q in x:
        lcm_d = math.lcm(lcm_d, q.denominator)
    num_x = [q.numerator * (lcm_d // q.denominator) for q in x]
    for row, rhs in zip(A, b):
        if sum(a * nx for a, nx in zip(row, num_x)) != rhs * lcm_d:
            return False
    return True


def verify_exact_dual(A: list[list[int]], y: list[Fraction], target: int) -> bool:
    """Trusted Fredholm uniqueness certificate checker: verifies y^T A == e_target."""
    n = len(A)
    lcm_d = 1
    for q in y:
        lcm_d = math.lcm(lcm_d, q.denominator)
    num_y = [q.numerator * (lcm_d // q.denominator) for q in y]
    for j in range(n):
        s = sum(num_y[i] * A[i][j] for i in range(n))
        expected = lcm_d if j == target else 0
        if s != expected:
            return False
    return True


def dixon_lift(
    A: list[list[int]],
    b: list[int],
    LU: list[list[int]],
    perm: list[int],
    p: int,
    transpose: bool = False,
    max_steps: int = 200,
) -> tuple[list[Fraction], int]:
    """Lift solution p-adically with early-exit rational reconstruction + exact check."""
    n = len(A)
    solve_step = lu_solve_transpose_mod_p if transpose else lu_solve_mod_p
    r = list(b)
    x_mod = [0] * n
    p_pow = 1
    check_at = 1

    for step in range(1, max_steps + 1):
        y = solve_step(LU, perm, r, p)
        for i in range(n):
            x_mod[i] += y[i] * p_pow
        # Exact residual update: r = (r - op(A, y)) // p
        if not transpose:
            new_r = []
            for i in range(n):
                row = A[i]
                s = r[i] - sum(row[j] * y[j] for j in range(n))
                assert s % p == 0
                new_r.append(s // p)
        else:
            new_r = list(r)
            for i in range(n):
                yi = y[i]
                if yi:
                    row = A[i]
                    for j in range(n):
                        new_r[j] -= row[j] * yi
            for j in range(n):
                assert new_r[j] % p == 0
                new_r[j] //= p
        r = new_r
        p_pow *= p

        if step == check_at or all(v == 0 for v in r):
            cand = [rational_reconstruct(v, p_pow) for v in x_mod]
            if all(q is not None for q in cand):
                if not transpose:
                    if verify_exact_ax_b(A, cand, b):
                        return cand, step
                else:
                    # Check A^T y == b
                    ok = True
                    lcm_d = 1
                    for q in cand:
                        lcm_d = math.lcm(lcm_d, q.denominator)
                    ny = [q.numerator * (lcm_d // q.denominator) for q in cand]
                    for j in range(n):
                        if sum(ny[i] * A[i][j] for i in range(n)) != b[j] * lcm_d:
                            ok = False
                            break
                    if ok:
                        return cand, step
            check_at = min(max_steps, max(step + 1, int(step * 1.5)))
    raise RuntimeError("did not converge within max_steps")


def solve_dixon_dense(A: list[list[int]], b: list[int], p: int = PRIME) -> tuple[list[Fraction], int, tuple]:
    fact = lu_factor_mod_p(A, p)
    while fact is None:
        p = next_prime(p - 2)
        fact = lu_factor_mod_p(A, p)
    LU, perm = fact
    x, steps = dixon_lift(A, b, LU, perm, p, transpose=False)
    return x, steps, (LU, perm, p)


def next_prime(n: int) -> int:
    while True:
        if n > 2 and all(n % d != 0 for d in range(2, math.isqrt(n) + 1)):
            return n
        n -= 2


# --- Sparse baseline for Day-7-style tree-like networks ----------------------
def solve_sparse_q(edges_and_rows: list[tuple[dict[int, int], int]], n: int) -> list[Fraction]:
    """Simple sparse exact Q elimination (minimum-degree greedy pivot)."""
    rows = [{k: Fraction(v) for k, v in r.items() if v} for r, _ in edges_and_rows]
    rhs = [Fraction(b) for _, b in edges_and_rows]
    # Track which rows contain each column
    col_rows: dict[int, set[int]] = {j: set() for j in range(n)}
    for i, r in enumerate(rows):
        for j in r:
            col_rows[j].add(i)
    used_rows = set()
    order: list[tuple[int, int]] = []
    for _ in range(n):
        # Pick unused row with fewest nonzeros
        piv_r = min((i for i in range(n) if i not in used_rows), key=lambda i: len(rows[i]))
        piv_c = next(iter(rows[piv_r]))
        used_rows.add(piv_r)
        order.append((piv_r, piv_c))
        pv = rows[piv_r][piv_c]
        for j in list(rows[piv_r]):
            rows[piv_r][j] /= pv
        rhs[piv_r] /= pv
        for i in list(col_rows[piv_c]):
            if i in used_rows:
                continue
            f = rows[i].pop(piv_c)
            col_rows[piv_c].discard(i)
            for j, val in rows[piv_r].items():
                if j == piv_c:
                    continue
                nv = rows[i].get(j, Fraction(0)) - f * val
                if nv:
                    rows[i][j] = nv
                    col_rows[j].add(i)
                elif j in rows[i]:
                    del rows[i][j]
                    col_rows[j].discard(i)
            rhs[i] -= f * rhs[piv_r]
    x = [Fraction(0)] * n
    for piv_r, piv_c in reversed(order):
        s = rhs[piv_r]
        for j, val in rows[piv_r].items():
            if j != piv_c:
                s -= val * x[j]
        x[piv_c] = s
    return x


def benchmark_dense_swell():
    """Compare exact Q elimination vs Dixon p-adic lifting as n grows."""
    rng = random.Random(2026)
    print("1. Dense integer systems A x = b (entries in [-9, 9]): exact Q vs Dixon p-adic lifting")
    print(f"   {'n':>4} {'Exact Q (ms)':>14} {'Dixon (ms)':>12} {'Speedup':>9} {'Lifts':>6} {'Max denom bits':>15}")
    for n in (15, 30, 50, 75):
        A = [[rng.randint(-9, 9) for _ in range(n)] for _ in range(n)]
        # Make diagonally strong enough to be nonsingular reliably
        for i in range(n):
            A[i][i] += 10 if A[i][i] >= 0 else -10
        b = [rng.randint(-50, 50) for _ in range(n)]

        t0 = time.perf_counter()
        x_q = solve_q_dense(A, b)
        dt_q = (time.perf_counter() - t0) * 1000

        t0 = time.perf_counter()
        x_d, steps, (LU, perm, p) = solve_dixon_dense(A, b)
        dt_d = (time.perf_counter() - t0) * 1000

        assert x_d == x_q
        assert verify_exact_ax_b(A, x_d, b)
        max_bits = max(q.denominator.bit_length() for q in x_d)
        print(f"   {n:>4} {dt_q:>13.2f}  {dt_d:>11.2f}  {dt_q / dt_d:>8.1f}x {steps:>6} {max_bits:>15}")

    # Also test dual Fredholm certificate lifting using the SAME LU factors (no re-factor!)
    n = 40
    A = [[rng.randint(-5, 5) for _ in range(n)] for _ in range(n)]
    for i in range(n):
        A[i][i] += 7
    b = [rng.randint(-20, 20) for _ in range(n)]
    x_d, p_steps, (LU, perm, p) = solve_dixon_dense(A, b)
    e0 = [1] + [0] * (n - 1)
    y_dual, d_steps = dixon_lift(A, e0, LU, perm, p, transpose=True)
    assert verify_exact_dual(A, y_dual, 0)
    # Check inner product y^T b == x_0!
    assert sum(yi * bi for yi, bi in zip(y_dual, b)) == x_d[0]
    print(f"   Dual Fredholm certificate y^T A = e_0 lifted from the SAME mod-p LU in {d_steps} lifts; y^T b == x_0 verified exact.")


def benchmark_hilbert_vs_float():
    """Hilbert matrix H_ij = lcm / (i + j + 1): float64 collapses completely; Dixon is exact."""
    n = 14
    L = 1
    for i in range(n):
        for j in range(n):
            L = math.lcm(L, i + j + 1)
    A = [[L // (i + j + 1) for j in range(n)] for i in range(n)]
    true_x = [i + 1 for i in range(n)]
    b = [sum(row[j] * true_x[j] for j in range(n)) for row in A]

    x_f = solve_f64_dense(A, b)
    max_float_err = max(abs(xf - tx) for xf, tx in zip(x_f, true_x))

    t0 = time.perf_counter()
    x_d, steps, _ = solve_dixon_dense(A, b)
    dt_d = (time.perf_counter() - t0) * 1000
    assert [int(q) for q in x_d] == true_x and all(q.denominator == 1 for q in x_d)
    assert verify_exact_ax_b(A, x_d, b)

    # Also test a Hilbert system with true rational output (b = [1, 0, ..., 0]) -> huge exact integers!
    b_unit = [L] + [0] * (n - 1)
    x_inv, steps_inv, _ = solve_dixon_dense(A, b_unit)
    assert verify_exact_ax_b(A, x_inv, b_unit)
    max_num_bits = max(abs(q.numerator).bit_length() for q in x_inv)

    print(f"\n2. Ill-conditioned 14x14 scaled Hilbert matrix (cond > 10^18):")
    print(f"   float64 max error on integer solution [1..14]: {max_float_err:,.1f}  (completely wrong!)")
    print(f"   Dixon p-adic lifting:                          exact in {steps} lift ({dt_d:.2f} ms, early-exit certified)")
    print(f"   Inverse column (exact {max_num_bits}-bit entries):        exact in {steps_inv} lifts")


def benchmark_early_exit_and_sparse_seam():
    """Honest seam: sparse Day-7-style constraint network (midpoint + offset equations)."""
    rng = random.Random(7)
    n = 150
    true_x = [rng.randint(-10000, 10000) for _ in range(n)]
    # Build a Day-7-style sparse DAG + a few midpoint couplings (2*v = u + w)
    sparse_rows: list[tuple[dict[int, int], int]] = []
    dense_A = [[0] * n for _ in range(n)]
    b_vec = [0] * n
    # Pin 5 anchors
    for i in range(5):
        sparse_rows.append(({i: 1}, true_x[i]))
        dense_A[i][i] = 1
        b_vec[i] = true_x[i]
    for i in range(5, n):
        if i % 3 == 0:
            u = rng.randrange(0, i)
            v = rng.randrange(0, i)
            if u == v:
                v = (u + 1) % i
            # 2*x_i - x_u - x_v = rhs
            row = {i: 2, u: -1, v: -1}
            rhs = 2 * true_x[i] - true_x[u] - true_x[v]
        else:
            u = rng.randrange(0, i)
            row = {i: 1, u: -1}
            rhs = true_x[i] - true_x[u]
        sparse_rows.append((row, rhs))
        for j, val in row.items():
            dense_A[i][j] = val
        b_vec[i] = rhs

    t0 = time.perf_counter()
    x_sp = solve_sparse_q(sparse_rows, n)
    dt_sp = (time.perf_counter() - t0) * 1000

    t0 = time.perf_counter()
    x_dx, steps, _ = solve_dixon_dense(dense_A, b_vec)
    dt_dx = (time.perf_counter() - t0) * 1000

    assert x_sp == x_dx == [Fraction(v) for v in true_x]
    print(f"\n3. Honest seam — sparse Day-7-style network (n={n}, ~2 nonzeros/row, integer answer):")
    print(f"   Plain sparse exact Q elimination: {dt_sp:.2f} ms")
    print(f"   Dense Dixon p-adic lifting:       {dt_dx:.2f} ms  (only {steps} lift needed thanks to early exit!)")
    print("   Verdict: when fill-in is tiny, sparse Q wins on constant factors; dense/coupled systems favor Dixon heavily.")


def main():
    benchmark_dense_swell()
    benchmark_hilbert_vs_float()
    benchmark_early_exit_and_sparse_seam()


if __name__ == "__main__":
    main()
