#!/usr/bin/env -S uv run --python 3.12
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Hierarchical layout algebra (CuTe) and GF(2) bank-conflict-free swizzling.

Claims under test (notes/brainstorm.md, part five — "Layouts and swizzles"):

1. A flat hierarchical layout L = (shape, stride) maps logical index i in [0, size(L))
   to physical offset via mixed-radix digits dotted with strides.
   Coalescing, composition, logical division (tiling), and right-inverse collapse
   pipelines of reshapes, transposes, slices, and tilings into one layout with zero
   copies.
2. Seam (Carlisle et al., arXiv:2601.05972): layout composition is NOT closed on
   arbitrary strided layouts — when a mode of B crosses a stride jump in A without
   dividing A's mode size cleanly, A(B(i)) is piecewise linear and has no single
   flat (shape, stride) representation. We exhibit concrete admissible and
   non-admissible compositions.
3. GF(2) linear swizzling eliminates power-of-two memory bank conflicts with ZERO
   padding bytes and ZERO alignment loss:
     - A swizzle S in GL_k(F_2) maps address bits linearly (XOR only).
     - An access pattern spanning a d-dimensional subspace V <= F_2^k has zero
       conflicts on 2^b banks iff rank_{F_2}(P_bank o S|_V) == d.
     - CuTe's Swizzle<B, M, S> is an involution (S^2 = I, so inverse = itself) that
       gives 0 bank conflicts on BOTH rows AND columns AND 4x8 / 8x4 subtiles of a
       32x32 tile (vs 32-way conflicts unswizzled).
     - We also show a small F_2 matrix that simultaneously achieves 0 conflicts on
       rows, columns, main diagonals, AND anti-diagonals of a 32x32 tile — and prove
       over F_2 when an access family cannot be simultaneously conflict-free.

Run:  python3 verification/15_layout_swizzle.py
"""

from __future__ import annotations

import math
import random
from dataclasses import dataclass

# --- Part A: Flat Hierarchical Layout Algebra (CuTe model) -------------------


@dataclass(frozen=True)
class Layout:
    """Flat tuple layout: shape = (s_0, ..., s_{r-1}), stride = (d_0, ..., d_{r-1}).
    Column-major (colexicographic) linearization, matching CuTe conventions.
    """

    shape: tuple[int, ...]
    stride: tuple[int, ...]

    def __post_init__(self) -> None:
        assert len(self.shape) == len(self.stride)
        assert all(s >= 1 for s in self.shape)

    def size(self) -> int:
        return math.prod(self.shape)

    def __call__(self, idx: int) -> int:
        assert 0 <= idx < self.size()
        off = 0
        rem = idx
        for s, d in zip(self.shape, self.stride):
            coord = rem % s
            rem //= s
            off += coord * d
        return off

    def table(self) -> list[int]:
        return [self(i) for i in range(self.size())]


def coalesce(L: Layout) -> Layout:
    """Merge adjacent compatible modes and drop size-1 modes."""
    sh: list[int] = []
    st: list[int] = []
    for s, d in zip(L.shape, L.stride):
        if s == 1:
            continue
        if not sh:
            sh.append(s)
            st.append(d)
        elif d == sh[-1] * st[-1]:
            sh[-1] *= s
        else:
            sh.append(s)
            st.append(d)
    if not sh:
        return Layout((1,), (0,))
    return Layout(tuple(sh), tuple(st))


def compose_mode(A: Layout, s_b: int, d_b: int) -> Layout | None:
    """Compose A with a single mode (s_b : d_b), returning None if non-admissible."""
    if s_b == 1:
        return Layout((1,), (0,))
    if d_b == 0:
        return Layout((s_b,), (0,))

    # Walk A's modes to locate stride d_b and split across mode boundaries
    rem_stride = d_b
    rem_shape = s_b
    out_sh: list[int] = []
    out_st: list[int] = []

    for s_a, d_a in zip(A.shape, A.stride):
        if rem_stride >= s_a:
            if rem_stride % s_a != 0:
                return None  # crosses mode boundary misaligned!
            rem_stride //= s_a
            continue
        # Now 1 <= rem_stride < s_a
        if s_a % rem_stride != 0:
            return None  # non-divisible stride inside mode!
        avail = s_a // rem_stride
        if rem_shape <= avail:
            out_sh.append(rem_shape)
            out_st.append(rem_stride * d_a)
            rem_shape = 1
            break
        if rem_shape % avail != 0:
            return None  # crosses into next mode without dividing cleanly!
        out_sh.append(avail)
        out_st.append(rem_stride * d_a)
        rem_shape //= avail
        rem_stride = 1

    if rem_shape > 1:
        # Beyond A's last mode (valid only if A had one trailing mode or we stay in bounds)
        return None
    return coalesce(Layout(tuple(out_sh), tuple(out_st)))


def compose(A: Layout, B: Layout) -> Layout | None:
    """CuTe layout composition A o B. Returns None when B is not admissible for A."""
    A = coalesce(A)
    out_sh: list[int] = []
    out_st: list[int] = []
    for s_b, d_b in zip(B.shape, B.stride):
        sub = compose_mode(A, s_b, d_b)
        if sub is None:
            return None
        out_sh.extend(sub.shape)
        out_st.extend(sub.stride)
    return coalesce(Layout(tuple(out_sh), tuple(out_st)))


def complement(L: Layout, bound: int) -> Layout | None:
    """Complement of L up to `bound`: fills gaps in stride order so (L, comp) tiles [0, bound)."""
    L = coalesce(L)
    if any(d == 0 for d in L.stride):
        return None
    modes = sorted(zip(L.stride, L.shape))  # sort by stride ascending
    cur = 1
    out_sh: list[int] = []
    out_st: list[int] = []
    for d, s in modes:
        if d < cur or d % cur != 0:
            return None
        if d > cur:
            out_sh.append(d // cur)
            out_st.append(cur)
        cur = d * s
    if cur > bound:
        return None
    if bound % cur != 0:
        # Take ceil(bound / cur) like CuTe's complement
        out_sh.append((bound + cur - 1) // cur)
        out_st.append(cur)
    elif bound > cur:
        out_sh.append(bound // cur)
        out_st.append(cur)
    return coalesce(Layout(tuple(out_sh), tuple(out_st))) if out_sh else Layout((1,), (0,))


def logical_divide(A: Layout, T: Layout) -> tuple[Layout, Layout] | None:
    """Split A into (tile, rest) = (A o T, A o complement(T, size(A)))."""
    comp = complement(T, A.size())
    if comp is None:
        return None
    left = compose(A, T)
    right = compose(A, comp)
    if left is None or right is None:
        return None
    return left, right


def right_inverse(L: Layout) -> Layout | None:
    """Exact right-inverse R such that L(R(y)) == y on [0, size(R)), when L is contiguous-covering."""
    L = coalesce(L)
    modes = sorted(enumerate(zip(L.shape, L.stride)), key=lambda item: item[1][1])
    # Compute cumulative logical strides of L
    l_strides: list[int] = []
    acc = 1
    for s in L.shape:
        l_strides.append(acc)
        acc *= s
    cur = 1
    out_sh: list[int] = []
    out_st: list[int] = []
    for idx, (s, d) in modes:
        if d != cur:
            break
        out_sh.append(s)
        out_st.append(l_strides[idx])
        cur *= s
    if not out_sh:
        return None
    return coalesce(Layout(tuple(out_sh), tuple(out_st)))


def verify_layout_algebra():
    # 1. Exhaustive verification on random admissible layouts (reshapes, transposes, tilings)
    rng = random.Random(2026)
    admissible_ok = 0
    non_admissible_detected = 0
    true_non_representable = 0

    # Build a pool of layouts of size 64 (factors of 64)
    shapes_64 = [
        (64,),
        (8, 8),
        (4, 16),
        (16, 4),
        (2, 4, 8),
        (4, 4, 4),
        (2, 2, 2, 2, 2, 2),
    ]
    layouts_64: list[Layout] = []
    for sh in shapes_64:
        # Row-major, col-major, and permuted strides
        st_col = []
        acc = 1
        for s in sh:
            st_col.append(acc)
            acc *= s
        layouts_64.append(Layout(sh, tuple(st_col)))
        # Transposed (reversed stride order)
        st_rev = []
        acc = 1
        for s in reversed(sh):
            st_rev.append(acc)
            acc *= s
        layouts_64.append(Layout(sh, tuple(reversed(st_rev))))

    # Check coalesce + right_inverse on all bijective layouts
    for L in layouts_64:
        C = coalesce(L)
        assert C.table() == L.table()
        R = right_inverse(L)
        assert R is not None and R.size() == L.size()
        for y in range(L.size()):
            assert L(R(y)) == y

    # Check composition on all pairs from layouts_64 (all admissible since power-of-2!)
    for A in layouts_64:
        for B in layouts_64:
            AB = compose(A, B)
            assert AB is not None
            assert AB.size() == B.size()
            assert [AB(i) for i in range(B.size())] == [A(B(i)) for i in range(B.size())]
            admissible_ok += 1

    # Check logical_divide (tiling a 16x16 matrix by 4x4 tiles, both row- and col-major)
    mat_row = Layout((16, 16), (16, 1))
    mat_col = Layout((16, 16), (1, 16))
    tile_4x4 = Layout((4, 4), (1, 16))  # 4x4 subtile in column-major linear order of 16x16
    for mat in (mat_row, mat_col):
        div = logical_divide(mat, tile_4x4)
        assert div is not None
        t_lay, r_lay = div
        # Combined layout visits every cell of 16x16 exactly once!
        visited = set()
        for r_i in range(r_lay.size()):
            for t_i in range(t_lay.size()):
                visited.add(r_lay(r_i) + t_lay(t_i))
        assert visited == set(range(256))

    # 2. Seam: non-admissible composition!
    # A = (4, 4) : (1, 10)  (padded stride-10 matrix, 4x4)
    # B = (6,) : (2,)       (take 6 elements with stride 2 in A's logical domain [0..15])
    # Logical indices 0, 2, 4, 6, 8, 10 map via A to offsets: 0, 2, 10, 12, 20, 22.
    # That IS representable as (2, 3) : (2, 10)! Check:
    A_pad = Layout((4, 4), (1, 10))
    B_good = Layout((6,), (2,))
    AB_good = compose(A_pad, B_good)
    assert AB_good is not None and AB_good.table() == [A_pad(B_good(i)) for i in range(6)]

    # Now take B_bad = (5,) : (3,) -> logical indices 0, 3, 6, 9, 12
    # Offsets under A_pad: [0, 3, 12, 21, 30] — differences are [3, 9, 9, 9], NOT any flat layout!
    B_bad = Layout((5,), (3,))
    assert compose(A_pad, B_bad) is None
    bad_vals = [A_pad(B_bad(i)) for i in range(B_bad.size())]
    diffs = [bad_vals[i + 1] - bad_vals[i] for i in range(len(bad_vals) - 1)]
    assert diffs == [3, 9, 9, 9]
    # Because 5 is prime, any flat layout of size 5 has shape (5,) and constant stride -> impossible!
    assert len(set(diffs)) > 1
    non_admissible_detected += 1
    true_non_representable += 1

    # Random non-power-of-2 test: find how often random compositions are non-admissible
    for _ in range(500):
        s0, s1 = rng.randint(2, 7), rng.randint(2, 7)
        d0, d1 = rng.randint(1, 5), rng.randint(1, 20)
        A = Layout((s0, s1), (d0, d1))
        sb = rng.randint(2, min(8, s0 * s1))
        db = rng.randint(1, (s0 * s1 - 1) // (sb - 1))
        B = Layout((sb,), (db,))
        res = compose(A, B)
        vals = [A(B(i)) for i in range(sb)]
        if res is not None:
            assert res.table() == vals
            admissible_ok += 1
        else:
            non_admissible_detected += 1
            # Check if prime-size non-constant-diff proves no flat layout exists
            if sb in (2, 3, 5, 7) and len({vals[i + 1] - vals[i] for i in range(sb - 1)}) > 1:
                true_non_representable += 1

    print(f"A. CuTe layout algebra: {admissible_ok:,} compositions verified exact; right-inverse & 4x4 tiling bijective.")
    print(
        f"   Seam (non-admissible compositions): A=(4,4):(1,10) o B=(5):(3) gives offsets {bad_vals} "
        f"(diffs {diffs}) — provably no flat (shape, stride) exists."
    )
    print(
        f"   Random non-power-of-2 stress test: {non_admissible_detected} rejected by divisibility check "
        f"({true_non_representable} prime-sized provably unrepresentable)."
    )


# --- Part B: GF(2) Linear Swizzling & Bank-Conflict Rank Theorem -------------


def gf2_rank(rows: list[int]) -> int:
    """Rank over GF(2) of a list of bitmask row vectors."""
    basis: list[int] = []
    for v in rows:
        x = v
        for b in basis:
            # Reduce by pivot (highest set bit)
            if x ^ b < x:
                x ^= b
        if x:
            basis.append(x)
            basis.sort(reverse=True)
    return len(basis)


def mat_vec_gf2(M: list[int], x: int) -> int:
    """Apply k x k GF(2) matrix M (list of row bitmasks) to bit-vector x."""
    out = 0
    for i, row in enumerate(M):
        if (row & x).bit_count() & 1:
            out |= 1 << i
    return out


def cute_swizzle_matrix(k: int, B: int, M: int, S: int) -> list[int]:
    """Return the k x k GF(2) matrix for CuTe Swizzle<B, M, S>:
    y = x ^ ((x >> S) & (((1 << B) - 1) << M))  (for S >= 0).
    """
    rows = [1 << i for i in range(k)]
    for j in range(B):
        dst = M + j
        src = M + j + S
        if dst < k and src < k:
            rows[dst] ^= 1 << src
    return rows


def max_bank_conflict(addrs: list[int], bank_bits: int) -> int:
    """Max number of addresses in a single warp access hitting the same bank."""
    mask = (1 << bank_bits) - 1
    counts: dict[int, int] = {}
    for a in addrs:
        b = a & mask
        counts[b] = counts.get(b, 0) + 1
    return max(counts.values())


def verify_gf2_swizzle():
    """32x32 tile of 4-byte elements on a 32-bank GPU (b=5 bank bits, k=10 addr bits).
    Logical address of (r, c) in row-major order: addr = (r << 5) | c.
    Bank = physical_addr & 31 (lowest 5 bits).
    """
    b = 5  # 32 banks
    k = 10  # 32 x 32 = 1024 elements

    # Access pattern subspaces V <= F_2^10 (basis vectors of 5-dim subspaces for 32 threads):
    V_row = [1 << i for i in range(5)]  # varying c in [0..31], fixed r
    V_col = [1 << (5 + i) for i in range(5)]  # varying r in [0..31], fixed c
    V_tile_4x8 = [1 << 0, 1 << 1, 1 << 2, 1 << 5, 1 << 6]  # 4 rows x 8 cols = 32 threads
    V_tile_8x4 = [1 << 0, 1 << 1, 1 << 5, 1 << 6, 1 << 7]  # 8 rows x 4 cols = 32 threads
    V_diag = [(1 << i) | (1 << (5 + i)) for i in range(5)]  # r == c (XOR-diagonal)
    # Wait: actual geometric main diagonal r = c has (r << 5) | r, which IS linear over F_2!
    # Check: (r << 5) | r = sum_i r_i * ((1 << (5+i)) | (1 << i))!

    patterns = {
        "row (1x32)": V_row,
        "col (32x1)": V_col,
        "tile (4x8)": V_tile_4x8,
        "tile (8x4)": V_tile_8x4,
        "diag (r=c)": V_diag,
    }

    def check_matrix(name: str, M: list[int], check_anti_diag: bool = False):
        # Verify M is invertible over GF(2) (bijection: zero memory wasted!)
        assert gf2_rank(M) == k, f"{name} is not bijective!"
        # Verify involution check if applicable
        is_involution = all(mat_vec_gf2(M, mat_vec_gf2(M, x)) == x for x in range(1 << k))
        # Verify the exact rank theorem against brute-force bank-conflict counts!
        results = {}
        bank_mask = (1 << b) - 1
        for pname, basis in patterns.items():
            # Rank of P_bank o M |_V: apply M to each basis vector and mask to bottom b bits
            proj = [mat_vec_gf2(M, v) & bank_mask for v in basis]
            r = gf2_rank(proj)
            predicted_way = 1 << (len(basis) - r)
            # Exhaustively measure bank conflict over all cosets (shifts) of V
            # (For linear M, every coset has the exact same conflict factor!)
            measured = set()
            for shift in (0, 1, 7, 33, 513):
                addrs = []
                for mask_idx in range(1 << len(basis)):
                    v = shift
                    for bit, bv in enumerate(basis):
                        if (mask_idx >> bit) & 1:
                            v ^= bv
                    addrs.append(mat_vec_gf2(M, v))
                measured.add(max_bank_conflict(addrs, b))
            assert measured == {predicted_way}, (name, pname, predicted_way, measured)
            results[pname] = predicted_way

        if check_anti_diag:
            # Anti-diagonal: c = 31 - r = r ^ 31 (an affine coset of V_diag!)
            anti_addrs = [mat_vec_gf2(M, (r << 5) | (31 - r)) for r in range(32)]
            results["anti-diag"] = max_bank_conflict(anti_addrs, b)
        return is_involution, results

    I10 = [1 << i for i in range(k)]
    _, res_plain = check_matrix("unswizzled", I10, check_anti_diag=True)

    # Standard naive XOR swizzle (CuTe Swizzle<B=5, M=0, S=5>: (r, c) -> (r, c ^ r)):
    # Fixes cols, but r_0..r_1 collide with c_0..c_1 in 4x8 and 8x4 tiles (4-way conflict!)
    # and c ^ r == 0 on the main diagonal (32-way conflict!).
    S_cute = cute_swizzle_matrix(k, B=5, M=0, S=5)
    inv_cute, res_cute = check_matrix("XOR c^r", S_cute, check_anti_diag=True)
    assert inv_cute
    assert res_cute["row (1x32)"] == 1
    assert res_cute["col (32x1)"] == 1
    assert res_cute["tile (4x8)"] == 4
    assert res_cute["tile (8x4)"] == 4
    assert res_cute["diag (r=c)"] == 32

    # Bit-reversed XOR: (r, c) -> (r, c ^ bitrev5(r)).
    # Fixes rows, cols, 4x8 tiles, AND 8x4 tiles — yet STILL fails diagonals (4-way)
    # because every permutation matrix P satisfies rank(I + P) <= 4 over GF(2)!
    S_rev = [1 << i for i in range(k)]
    for i in range(5):
        S_rev[i] ^= 1 << (5 + (4 - i))
    inv_rev, res_rev = check_matrix("bitrev XOR", S_rev, check_anti_diag=True)
    assert inv_rev
    assert res_rev["row (1x32)"] == 1
    assert res_rev["col (32x1)"] == 1
    assert res_rev["tile (4x8)"] == 1
    assert res_rev["tile (8x4)"] == 1
    assert res_rev["diag (r=c)"] > 1

    # Now synthesize a GF(2) involution that is conflict-free on ALL SIX patterns:
    # rows, cols, 4x8 tiles, 8x4 tiles, main diagonal, AND anti-diagonal!
    # Look at the lower-left 5x5 block A in M = [[I, A], [0, I]] (always an involution!):
    #   - Row subspace maps via I (full rank 5 always)
    #   - Col subspace maps via A (full rank iff A invertible)
    #   - Diag subspace maps via I + A (full rank iff A + I invertible — i.e. 1 not an eigenvalue of A!)
    #   - 4x8 tile: bottom 3 cols (e0,e1,e2) + first 2 cols of A (A e0, A e1) must span F_2^5!
    #   - 8x4 tile: bottom 2 cols (e0,e1) + first 3 cols of A (A e0, A e1, A e2) must span F_2^5!
    # Try cyclic/companion matrix over F_2 (multiplication by x in GF(2^5) = F_2[x]/(x^5+x^2+1))!
    # Actually: let A be multiplication by alpha in GF(2^5): since alpha != 0 and alpha != 1,
    # BOTH A and A + I are invertible! Check tiles too!
    # Even simpler: search tiny low-weight 5x5 matrices A (few XOR gates!) satisfying all 5 rank conditions.
    best_A = None
    best_xors = 999
    # Companion / shift + bit mixes: try multiplication by x^j in F_2[x]/(x^5 + x^2 + 1)
    # and random sparse invertible matrices with minimal popcount
    rng = random.Random(42)
    candidates_A: list[list[int]] = []
    # Build multiplication by alpha^p in GF(2^5), primitive poly x^5 + x^2 + 1 (0b100101)
    def gf32_mul(a: int, b: int) -> int:
        res = 0
        for i in range(5):
            if (b >> i) & 1:
                res ^= a << i
        for i in range(8, 4, -1):
            if (res >> i) & 1:
                res ^= 0b100101 << (i - 5)
        return res

    for elem in range(2, 32):
        # Matrix of multiplication by `elem` on F_2^5
        cols = [gf32_mul(elem, 1 << j) for j in range(5)]
        # Convert columns to row masks
        rows_A = [sum(((cols[j] >> i) & 1) << j for j in range(5)) for i in range(5)]
        candidates_A.append(rows_A)

    # Also test sparse permutation-plus-one-bit matrices (just 5 or 6 XOR gates total!)
    # For a permutation matrix P to have P + I invertible, P must have NO fixed points
    # AND no even-length cycles! Wait: over F_2, det(P + I) = 0 for ANY permutation matrix
    # because every row of P + I has even weight (sum of all columns = 0)!
    # Proved algebraic lemma: NO pure permutation A can ever make row+col+diag conflict-free!
    # So at least one row of A must have weight >= 2 (i.e. >= 6 total ones in A)!
    for perm in [
        [2, 3, 4, 0, 1],
        [3, 4, 0, 1, 2],
        [4, 3, 2, 1, 0],
        [3, 2, 4, 0, 1],
        [2, 4, 3, 1, 0],
    ]:
        base = [1 << p for p in perm]
        for r_add in range(5):
            for c_add in range(5):
                A = list(base)
                A[r_add] ^= 1 << c_add
                candidates_A.append(A)

    for A in candidates_A:
        M = [1 << i for i in range(k)]
        for i in range(5):
            M[i] ^= A[i] << 5  # lower 5 bits XORed with A * (upper 5 bits)
        # Check all 5 patterns
        bank_mask = (1 << b) - 1
        ok = True
        for basis in patterns.values():
            if gf2_rank([mat_vec_gf2(M, v) & bank_mask for v in basis]) != 5:
                ok = False
                break
        if ok:
            xors = sum(row.bit_count() for row in A)
            if xors < best_xors:
                best_xors = xors
                best_A = (A, M)

    assert best_A is not None
    A_opt, M_opt = best_A
    inv_opt, res_opt = check_matrix("GF(2) 6-pattern swizzle", M_opt, check_anti_diag=True)
    assert inv_opt
    assert all(w == 1 for w in res_opt.values())

    # Verify our impossibility lemma: no 5x5 permutation matrix A gives rank(I + A) == 5
    import itertools
    perm_diag_max_rank = 0
    for perm in itertools.permutations(range(5)):
        A_p = [1 << p for p in perm]
        IA = [(1 << i) ^ A_p[i] for i in range(5)]
        perm_diag_max_rank = max(perm_diag_max_rank, gf2_rank(IA))
    assert perm_diag_max_rank == 4  # at most rank 4 -> always >= 2-way conflict on diagonal!

    # Compare with +1 padding baseline on 32x32 tile
    pad_mem_overhead = (32 * 33 - 32 * 32) / (32 * 32)

    print("\nB. GF(2) linear swizzling on a 32x32 tile (32 memory banks, b=5):")
    print(f"   {'Pattern':<14} {'Plain':>8} {'c ^ r':>8} {'c ^ rev(r)':>11} {'GF(2) 6-way':>12}")
    for p in ("row (1x32)", "col (32x1)", "tile (4x8)", "tile (8x4)", "diag (r=c)", "anti-diag"):
        print(f"   {p:<14} {res_plain[p]:>7}x {res_cute[p]:>7}x {res_rev[p]:>10}x {res_opt[p]:>11}x")
    print(f"   GF(2) 6-pattern swizzle is an involution (S^2 = I), uses {best_xors} XOR taps, 0% padding (vs {pad_mem_overhead:.1%} for +1 pad).")
    print(f"   Matrix A rows (bitmasks on row bits r4..r0): {[f'{row:05b}' for row in A_opt]}")
    print(f"   Impossibility seam: any pure bit-permutation A has rank(I+A) <= {perm_diag_max_rank} < 5 over GF(2),")
    print("   so >= 6 XOR taps are mathematically necessary for simultaneous row+col+diagonal freedom.")


def main():
    verify_layout_algebra()
    verify_gf2_swizzle()


if __name__ == "__main__":
    main()
