#!/usr/bin/env -S uv run --python 3.12
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Compute without materializing: reversible-monoid SLPs and wavelet matrices.

Claims under test (notes/brainstorm.md, part five — "Compute without decompressing"):

1. Reversible-Monoid Straight-Line Programs (SLPs):
   Any array constructed from seeds, concat (++), reverse (rev), repeat, and slices
   forms a DAG of size g representing length N up to 2^g.
   Lifting ANY associative monoid (M, +, e) to the involutive monoid (M x M^op)
   with rev(a, b) = (b, a) lets reverse run in O(1) and lets ANY slice reduction
   — including NON-COMMUTATIVE ones like Kadane maximum subarray sum, polynomial
   rolling hash, and finite-state (DFA) lexing! — run in O(depth) time on slices
   of length 10^100 without materializing a single element.
2. Wavelet Matrix (Claude, Navarro, Ordonez 2015):
   An immutable physical representation using n * ceil(log2(sigma)) + o(n) bits
   (the same size as the raw packed array!) that answers random access, slice
   frequency (rank), k-th occurrence (select / where), slice k-th smallest
   (median / top-k), and 2D orthogonal range counts in O(log sigma) time.
   We measure build cost vs per-query speedup against plain slice-and-sort and
   slice-count to find the exact break-even number of queries.

Run:  python3 verification/16_compressed_arrays.py
"""

from __future__ import annotations

import random
import statistics
import time
from dataclasses import dataclass

# --- Part A: Reversible-Monoid SLP (DAG array with O(1) reverse) -------------


class Monoid:
    """Associative monoid (M, op, empty) with element embedding from an integer/char."""

    def empty(self):
        raise NotImplementedError

    def single(self, x):
        raise NotImplementedError

    def op(self, a, b):
        raise NotImplementedError


class SumCountMonoid(Monoid):
    """Commutative: (sum, count, min, max)."""

    def empty(self):
        return (0, 0, None, None)

    def single(self, x: int):
        return (x, 1, x, x)

    def op(self, a, b):
        if a[1] == 0:
            return b
        if b[1] == 0:
            return a
        return (a[0] + b[0], a[1] + b[1], min(a[2], b[2]), max(a[3], b[3]))


class KadaneMonoid(Monoid):
    """NON-COMMUTATIVE! Maximum contiguous subarray sum: (total, max_pref, max_suff, best)."""

    def empty(self):
        return (0, 0, 0, 0)

    def single(self, x: int):
        p = max(0, x)
        return (x, p, p, p)

    def op(self, a, b):
        tot = a[0] + b[0]
        pref = max(a[1], a[0] + b[1])
        suff = max(b[2], b[0] + a[2])
        best = max(a[3], b[3], a[2] + b[1])
        return (tot, pref, suff, best)


class RollingHashMonoid(Monoid):
    """NON-COMMUTATIVE! Polynomial hash mod P: (hash, base^len mod P)."""

    P = (1 << 61) - 1
    B = 911382323

    def empty(self):
        return (0, 1)

    def single(self, x: int):
        return ((x + 1000) % self.P, self.B)

    def op(self, a, b):
        return ((a[0] * b[1] + b[0]) % self.P, (a[1] * b[1]) % self.P)


class WordCountDFAMonoid(Monoid):
    """NON-COMMUTATIVE! Counts maximal positive runs (like counting tokens/words in a lexer).
    State in {0: outside run, 1: inside run}.
    Transition summary: ((next_state_from_0, words_started_from_0),
                         (next_state_from_1, words_started_from_1)).
    """

    def empty(self):
        return ((0, 0), (1, 0))

    def single(self, x: int):
        if x > 0:
            return ((1, 1), (1, 0))  # 0->1 starts a run; 1->1 continues it
        return ((0, 0), (0, 0))

    def op(self, a, b):
        s0, c0 = a[0]
        s1, c1 = a[1]
        ns0, nc0 = b[s0]
        ns1, nc1 = b[s1]
        return ((ns0, c0 + nc0), (ns1, c1 + nc1))


@dataclass
class SLPNode:
    length: int
    kind: str  # "leaf", "concat", "repeat"
    # Each node stores (fwd_summary, rev_summary) per monoid!
    # That lifts ANY associative monoid to an involutive monoid so reverse is O(1).
    leaf: tuple[int, ...] = ()
    left: SLPNode | None = None
    right: SLPNode | None = None
    reversed_flag: bool = False  # used for O(1) view flips
    child: SLPNode | None = None
    times: int = 1
    summaries: dict[str, tuple[object, object]] = None  # name -> (fwd, rev)


class SLPEngine:
    def __init__(self, monoids: dict[str, Monoid]) -> None:
        self.monoids = monoids

    def _combine_pair(self, m: Monoid, a_pair, b_pair):
        # (a_fwd, a_rev) * (b_fwd, b_rev) = (a_fwd * b_fwd, b_rev * a_rev)
        return (m.op(a_pair[0], b_pair[0]), m.op(b_pair[1], a_pair[1]))

    def _pow_pair(self, m: Monoid, pair, k: int):
        res = (m.empty(), m.empty())
        base = pair
        while k > 0:
            if k & 1:
                res = self._combine_pair(m, res, base)
            base = self._combine_pair(m, base, base)
            k >>= 1
        return res

    def from_seq(self, xs: tuple[int, ...]) -> SLPNode:
        sums = {}
        for name, m in self.monoids.items():
            fwd = m.empty()
            for x in xs:
                fwd = m.op(fwd, m.single(x))
            rev = m.empty()
            for x in reversed(xs):
                rev = m.op(rev, m.single(x))
            sums[name] = (fwd, rev)
        return SLPNode(length=len(xs), kind="leaf", leaf=xs, summaries=sums)

    def reverse(self, node: SLPNode) -> SLPNode:
        """O(1) reversal: flip flag and swap (fwd, rev) summaries."""
        sums = {name: (r, f) for name, (f, r) in node.summaries.items()}
        return SLPNode(
            length=node.length,
            kind=node.kind,
            leaf=node.leaf,
            left=node.left,
            right=node.right,
            reversed_flag=not node.reversed_flag,
            child=node.child,
            times=node.times,
            summaries=sums,
        )

    def concat(self, a: SLPNode, b: SLPNode) -> SLPNode:
        if a.length == 0:
            return b
        if b.length == 0:
            return a
        sums = {
            name: self._combine_pair(m, a.summaries[name], b.summaries[name])
            for name, m in self.monoids.items()
        }
        return SLPNode(length=a.length + b.length, kind="concat", left=a, right=b, summaries=sums)

    def repeat(self, a: SLPNode, times: int) -> SLPNode:
        assert times >= 0
        if times == 0 or a.length == 0:
            return self.from_seq(())
        if times == 1:
            return a
        sums = {
            name: self._pow_pair(m, a.summaries[name], times)
            for name, m in self.monoids.items()
        }
        return SLPNode(length=a.length * times, kind="repeat", child=a, times=times, summaries=sums)

    def query_slice(self, node: SLPNode, lo: int, hi: int, name: str):
        """Exact monoid reduction over node[lo:hi] in O(depth) time!"""
        assert 0 <= lo <= hi <= node.length
        m = self.monoids[name]
        if lo == hi:
            return m.empty()
        if lo == 0 and hi == node.length:
            return node.summaries[name][0]

        # If this node is reversed, map [lo, hi) to [N - hi, N - lo) on unreversed view,
        # and take the opposite summary (or reverse the sub-query).
        if node.reversed_flag:
            unrev = self.reverse(node)
            # We need the REVERSED reduction of unrev[N - hi : N - lo].
            return self._query_slice_rev(unrev, node.length - hi, node.length - lo, name)

        if node.kind == "leaf":
            acc = m.empty()
            for x in node.leaf[lo:hi]:
                acc = m.op(acc, m.single(x))
            return acc

        if node.kind == "concat":
            mid = node.left.length
            if hi <= mid:
                return self.query_slice(node.left, lo, hi, name)
            if lo >= mid:
                return self.query_slice(node.right, lo - mid, hi - mid, name)
            return m.op(
                self.query_slice(node.left, lo, mid, name),
                self.query_slice(node.right, 0, hi - mid, name),
            )

        if node.kind == "repeat":
            c = node.child
            clen = c.length
            b0, r0 = divmod(lo, clen)
            b1, r1 = divmod(hi - 1, clen)
            if b0 == b1:
                return self.query_slice(c, r0, r1 + 1, name)
            head = self.query_slice(c, r0, clen, name)
            full_blocks = b1 - b0 - 1
            mid_val = self._pow_pair(m, c.summaries[name], full_blocks)[0] if full_blocks > 0 else m.empty()
            tail = self.query_slice(c, 0, r1 + 1, name)
            return m.op(m.op(head, mid_val), tail)

        raise ValueError(node.kind)

    def _query_slice_rev(self, node: SLPNode, lo: int, hi: int, name: str):
        """Reduce the REVERSE of node[lo:hi] in O(depth) time."""
        m = self.monoids[name]
        if lo == hi:
            return m.empty()
        if lo == 0 and hi == node.length:
            return node.summaries[name][1]
        if node.reversed_flag:
            unrev = self.reverse(node)
            return self.query_slice(unrev, node.length - hi, node.length - lo, name)
        if node.kind == "leaf":
            acc = m.empty()
            for x in reversed(node.leaf[lo:hi]):
                acc = m.op(acc, m.single(x))
            return acc
        if node.kind == "concat":
            mid = node.left.length
            if hi <= mid:
                return self._query_slice_rev(node.left, lo, hi, name)
            if lo >= mid:
                return self._query_slice_rev(node.right, lo - mid, hi - mid, name)
            # Reversing (left_part ++ right_part) = rev(right_part) ++ rev(left_part)
            return m.op(
                self._query_slice_rev(node.right, 0, hi - mid, name),
                self._query_slice_rev(node.left, lo, mid, name),
            )
        if node.kind == "repeat":
            c = node.child
            clen = c.length
            b0, r0 = divmod(lo, clen)
            b1, r1 = divmod(hi - 1, clen)
            if b0 == b1:
                return self._query_slice_rev(c, r0, r1 + 1, name)
            # Reversing head ++ mid^k ++ tail = rev(tail) ++ rev(mid)^k ++ rev(head)
            rtail = self._query_slice_rev(c, 0, r1 + 1, name)
            full_blocks = b1 - b0 - 1
            rmid = self._pow_pair(m, c.summaries[name], full_blocks)[1] if full_blocks > 0 else m.empty()
            rhead = self._query_slice_rev(c, r0, clen, name)
            return m.op(m.op(rtail, rmid), rhead)
        raise ValueError(node.kind)


def verify_slp():
    monoids = {
        "sum": SumCountMonoid(),
        "kadane": KadaneMonoid(),
        "hash": RollingHashMonoid(),
        "words": WordCountDFAMonoid(),
    }
    eng = SLPEngine(monoids)
    rng = random.Random(2026)

    # 1. Exact check against materialized arrays on random DAGs of concat/reverse/repeat
    seed = tuple(rng.randint(-5, 5) for _ in range(7))
    node = eng.from_seq(seed)
    flat = list(seed)
    for step in range(9):
        kind = step % 3
        if kind == 0:
            # Day-8-style: append reversed copy of self!
            node = eng.concat(node, eng.reverse(node))
            flat = flat + list(reversed(flat))
        elif kind == 1:
            extra = tuple(rng.randint(-5, 5) for _ in range(3))
            node = eng.concat(eng.from_seq(extra), node)
            flat = list(extra) + flat
        else:
            node = eng.repeat(node, 2)
            flat = flat * 2
    assert node.length == len(flat)

    # Test 200 random slices across all 4 monoids (3 of which are NON-COMMUTATIVE!)
    for _ in range(200):
        lo = rng.randint(0, len(flat))
        hi = rng.randint(lo, len(flat))
        sub = flat[lo:hi]
        for name, m in monoids.items():
            got = eng.query_slice(node, lo, hi, name)
            exp = m.empty()
            for x in sub:
                exp = m.op(exp, m.single(x))
            assert got == exp, (name, lo, hi, got, exp)

    # 2. Now build a >10^100-length Day-8-style sequence (alternating x ++ rev(x), repeat 3)
    # Seed has net sum -1 so global sum is negative while Kadane finds the exact local positive peak!
    big = eng.from_seq((3, -4, 5, -6, 2, -3, 2))
    for i in range(260):
        if i % 2 == 0:
            big = eng.concat(big, eng.reverse(big))
        else:
            big = eng.repeat(big, 3)
    assert big.length > 10**100

    # Reduce a slice of length 10^50 starting at offset 10^99!
    lo = 10**99
    hi = lo + 10**50
    t0 = time.perf_counter()
    res_sum = eng.query_slice(big, lo, hi, "sum")
    res_kad = eng.query_slice(big, lo, hi, "kadane")
    res_hash = eng.query_slice(big, lo, hi, "hash")
    res_words = eng.query_slice(big, lo, hi, "words")
    dt_ms = (time.perf_counter() - t0) * 1000

    # Sanity check: count in sum monoid equals exact slice length 10^50!
    assert res_sum[1] == 10**50
    # And check additivity across a split point inside the 10^50 slice!
    mid = lo + 37 * 10**48
    for name, m in monoids.items():
        left_r = eng.query_slice(big, lo, mid, name)
        right_r = eng.query_slice(big, mid, hi, name)
        whole_r = eng.query_slice(big, lo, hi, name)
        assert m.op(left_r, right_r) == whole_r

    print(f"A. Reversible-monoid SLP: 200 random slices x 4 monoids (3 non-commutative) match materialized array of length {len(flat):,}.")
    print(
        f"   10^50-element slice inside a {big.length:.2e}-element DAG reduced across all 4 monoids in {dt_ms:.3f} ms:"
    )
    print(f"     sum={res_sum[0]:.3e}, max_subarray={res_kad[3]:.3e}, positive_runs={res_words[0][1]:.3e}, hash={res_hash[0]}")


# --- Part B: Wavelet Matrix (Claude, Navarro, Ordonez 2015) ------------------


class BitVector:
    """Simple rank/select bitvector using Python big-int bit_count on 64-bit chunks."""

    def __init__(self, bits: list[int]) -> None:
        self.n = len(bits)
        self.words: list[int] = []
        self.prefix_ones: list[int] = [0]
        total = 0
        for i in range(0, self.n, 64):
            w = 0
            for j, b in enumerate(bits[i : i + 64]):
                if b:
                    w |= 1 << j
            self.words.append(w)
            total += w.bit_count()
            self.prefix_ones.append(total)
        self.total_ones = total
        self.total_zeros = self.n - total

    def get(self, i: int) -> int:
        return (self.words[i >> 6] >> (i & 63)) & 1

    def rank1(self, i: int) -> int:
        """Number of 1s in bits[0:i]."""
        w_idx = i >> 6
        rem = i & 63
        c = self.prefix_ones[w_idx]
        if rem:
            c += (self.words[w_idx] & ((1 << rem) - 1)).bit_count()
        return c

    def rank0(self, i: int) -> int:
        return i - self.rank1(i)

    def select1(self, k: int) -> int:
        """0-based index of the k-th 1-bit (0-indexed k). Binary search over blocks."""
        lo, hi = 0, len(self.words) - 1
        while lo < hi:
            mid = (lo + hi) // 2
            if self.prefix_ones[mid + 1] > k:
                hi = mid
            else:
                lo = mid + 1
        rem = k - self.prefix_ones[lo]
        w = self.words[lo]
        # Find the rem-th set bit in 64-bit word w
        for b in range(64):
            if (w >> b) & 1:
                if rem == 0:
                    return (lo << 6) + b
                rem -= 1
        raise IndexError("select1 out of range")

    def select0(self, k: int) -> int:
        lo, hi = 0, len(self.words) - 1
        while lo < hi:
            mid = (lo + hi) // 2
            zeros_before_end = min((mid + 1) << 6, self.n) - self.prefix_ones[mid + 1]
            if zeros_before_end > k:
                hi = mid
            else:
                lo = mid + 1
        zeros_before = (lo << 6) - self.prefix_ones[lo]
        rem = k - zeros_before
        w = self.words[lo]
        for b in range(64):
            if not ((w >> b) & 1):
                if rem == 0:
                    return (lo << 6) + b
                rem -= 1
        raise IndexError("select0 out of range")


class WaveletMatrix:
    """Wavelet matrix over integers in [0, 2^bits)."""

    def __init__(self, data: list[int], bits: int) -> None:
        self.n = len(data)
        self.bits = bits
        self.levels: list[BitVector] = []
        self.mid: list[int] = []  # number of 0s at each level
        cur = list(data)
        for level in range(bits - 1, -1, -1):
            bvec = [(x >> level) & 1 for x in cur]
            bv = BitVector(bvec)
            self.levels.append(bv)
            self.mid.append(bv.total_zeros)
            zeros = [x for x, b in zip(cur, bvec) if b == 0]
            ones = [x for x, b in zip(cur, bvec) if b == 1]
            cur = zeros + ones

    def access(self, i: int) -> int:
        val = 0
        pos = i
        for d, bv in enumerate(self.levels):
            bit = bv.get(pos)
            val = (val << 1) | bit
            if bit == 0:
                pos = bv.rank0(pos)
            else:
                pos = self.mid[d] + bv.rank1(pos)
        return val

    def rank(self, lo: int, hi: int, val: int) -> int:
        """Count occurrences of `val` in data[lo:hi]."""
        for d, bv in enumerate(self.levels):
            bit = (val >> (self.bits - 1 - d)) & 1
            if bit == 0:
                lo = bv.rank0(lo)
                hi = bv.rank0(hi)
            else:
                lo = self.mid[d] + bv.rank1(lo)
                hi = self.mid[d] + bv.rank1(hi)
        return hi - lo

    def quantile(self, lo: int, hi: int, k: int) -> int:
        """k-th smallest element (0-indexed) in data[lo:hi] in O(log sigma) time!"""
        assert 0 <= k < hi - lo
        val = 0
        for d, bv in enumerate(self.levels):
            z_lo = bv.rank0(lo)
            z_hi = bv.rank0(hi)
            zeros_in_range = z_hi - z_lo
            if k < zeros_in_range:
                lo, hi = z_lo, z_hi
                val <<= 1
            else:
                k -= zeros_in_range
                lo = self.mid[d] + (lo - z_lo)
                hi = self.mid[d] + (hi - z_hi)
                val = (val << 1) | 1
        return val

    def range_count_lt(self, lo: int, hi: int, upper: int) -> int:
        """Count elements strictly less than `upper` in data[lo:hi]."""
        if upper <= 0:
            return 0
        if upper >= (1 << self.bits):
            return hi - lo
        total = 0
        for d, bv in enumerate(self.levels):
            bit = (upper >> (self.bits - 1 - d)) & 1
            z_lo = bv.rank0(lo)
            z_hi = bv.rank0(hi)
            if bit == 0:
                lo, hi = z_lo, z_hi
            else:
                total += z_hi - z_lo
                lo = self.mid[d] + (lo - z_lo)
                hi = self.mid[d] + (hi - z_hi)
        return total

    def range_count(self, lo: int, hi: int, v_lo: int, v_hi: int) -> int:
        """2D orthogonal range count: #{i in [lo, hi) : v_lo <= data[i] < v_hi}."""
        return self.range_count_lt(lo, hi, v_hi) - self.range_count_lt(lo, hi, v_lo)

    def select(self, val: int, k: int) -> int:
        """Index of the k-th occurrence of `val` (0-indexed), i.e., (where (= val))[k]."""
        # Descend to find range of `val` at the bottom, then ascend via select0/select1!
        lo, hi = 0, self.n
        for d, bv in enumerate(self.levels):
            bit = (val >> (self.bits - 1 - d)) & 1
            if bit == 0:
                lo = bv.rank0(lo)
                hi = bv.rank0(hi)
            else:
                lo = self.mid[d] + bv.rank1(lo)
                hi = self.mid[d] + bv.rank1(hi)
        if k >= hi - lo:
            return -1
        pos = lo + k
        for d in range(self.bits - 1, -1, -1):
            bv = self.levels[d]
            bit = (val >> (self.bits - 1 - d)) & 1
            if bit == 0:
                pos = bv.select0(pos)
            else:
                pos = bv.select1(pos - self.mid[d])
        return pos


def verify_wavelet_matrix():
    rng = random.Random(2026)
    # 1. Exact verification on random array
    bits = 8
    n_test = 400
    arr = [rng.randrange(1 << bits) for _ in range(n_test)]
    wm = WaveletMatrix(arr, bits)

    for i in range(n_test):
        assert wm.access(i) == arr[i]

    for _ in range(300):
        lo = rng.randrange(n_test)
        hi = rng.randrange(lo + 1, n_test + 1)
        sub = arr[lo:hi]
        v = rng.randrange(1 << bits)
        assert wm.rank(lo, hi, v) == sub.count(v)
        k = rng.randrange(len(sub))
        assert wm.quantile(lo, hi, k) == sorted(sub)[k]
        vlo = rng.randrange(1 << bits)
        vhi = rng.randrange(vlo, (1 << bits) + 1)
        assert wm.range_count(lo, hi, vlo, vhi) == sum(vlo <= x < vhi for x in sub)

    for v in range(30):
        positions = [i for i, x in enumerate(arr) if x == v]
        for k, p in enumerate(positions):
            assert wm.select(v, k) == p
        assert wm.select(v, len(positions)) == -1

    # 2. Benchmark: build cost vs slice-median query cost against plain sorted(arr[lo:hi])[k]
    n_bench = 50_000
    bits_b = 12  # alphabet size 4,096
    bench_arr = [rng.randrange(1 << bits_b) for _ in range(n_bench)]
    queries = []
    for _ in range(50):
        lo = rng.randrange(0, n_bench // 2)
        hi = rng.randrange(lo + n_bench // 4, n_bench)
        queries.append((lo, hi, (hi - lo) // 2))

    # Build time
    t0 = time.perf_counter()
    wm_b = WaveletMatrix(bench_arr, bits_b)
    build_ms = (time.perf_counter() - t0) * 1000

    # Warm-up & verify exact agreement on all 50 queries
    for lo, hi, k in queries:
        assert wm_b.quantile(lo, hi, k) == sorted(bench_arr[lo:hi])[k]

    def median_us(fn, reps=5):
        samples = []
        for _ in range(reps):
            s = time.perf_counter()
            fn()
            samples.append((time.perf_counter() - s) * 1e6)
        return statistics.median(samples)

    wm_batch_us = median_us(lambda: [wm_b.quantile(lo, hi, k) for lo, hi, k in queries])
    sort_batch_us = median_us(lambda: [sorted(bench_arr[lo:hi])[k] for lo, hi, k in queries])
    wm_per_q_us = wm_batch_us / len(queries)
    sort_per_q_us = sort_batch_us / len(queries)
    speedup = sort_per_q_us / wm_per_q_us
    breakeven = build_ms * 1000 / max(sort_per_q_us - wm_per_q_us, 1e-9)

    # Space accounting: n * bits bits for bitvectors + ~1 bit/64-bit word for prefix sums (1/64 overhead? Actually 64 bits per 64-bit word if stored naively as u64, or 32-bit superblocks per 512 bits = 6.25%)
    raw_bits = n_bench * bits_b
    wm_bits_bv = n_bench * bits_b
    wm_bits_rank_superblock = (n_bench // 512) * 32 * bits_b  # standard succinct 6.25% overhead

    print(f"\nB. Wavelet Matrix: access, rank, select, quantile, and 2D range count verified exact on {n_test} elements.")
    print(f"   Benchmark (n={n_bench:,}, alphabet=2^{bits_b}, 50 slice-median queries on slices of ~{n_bench//2:,}):")
    print(f"     build time:            {build_ms:.2f} ms  (pure Python)")
    print(f"     plain slice + sort:    {sort_per_q_us:,.1f} us / query")
    print(f"     wavelet matrix:        {wm_per_q_us:,.1f} us / query  ({speedup:,.0f}x faster per query)")
    print(f"     break-even queries:    ~{math.ceil(breakeven)} slice-median queries pay for the Python build")
    print(
        f"     succinct storage:      {wm_bits_bv // 8:,} B bitvectors + "
        f"{wm_bits_rank_superblock // 8:,} B rank index ({wm_bits_rank_superblock / raw_bits:.1%} over packed raw)"
    )


import math


def main():
    verify_slp()
    verify_wavelet_matrix()


if __name__ == "__main__":
    main()
