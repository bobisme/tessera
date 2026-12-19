#!/usr/bin/env -S uv run --python 3.12
# /// script
# requires-python = ">=3.12"
# dependencies = ["z3-solver"]
# ///
"""Discover the laws of a small array vocabulary, then prove the ones that can be proved.

Claims under test (notes/brainstorm.md, "Laws choose the plan" and "Evidence upgrades"):

1. Law tables need not be written by hand. Enumerating short pipelines over
   17 primitives and comparing their outputs on a bank of inputs yields the
   candidate laws. Dropping every law that follows from smaller ones by
   equational reasoning leaves a short independent list.
2. A whole fragment is decidable. Pipelines built from rearrangements
   (reverse, rotate, drop, first, last, length) and elementwise maps are equal
   exactly when their index maps are equal, and equality of index maps is a
   question in linear integer arithmetic. Z3 settles each one, empty arrays
   and failure cases included.
3. The remaining laws sort into a few families, each backed by one theorem:
   commutative reductions ignore order, idempotent ones ignore duplicates,
   order primitives commute with increasing maps, sums with linear maps.

Run:  uv run --python 3.12 verification/01_laws_from_enumeration.py [--len 4] [--all]
"""

# pyright: reportOperatorIssue=false, reportArgumentType=false, reportCallIssue=false
from __future__ import annotations

import itertools
import random
import sys
import time
from collections import defaultdict
from typing import Callable, NamedTuple

import z3

ERR = "⊥"
BIG = 200_000


class Op(NamedTuple):
    name: str
    glyph: str
    sig: dict[str, str]  # input type -> output type; A = array, S = scalar
    fn: Callable


def _elementwise(f):
    return lambda v: tuple(f(x) for x in v) if isinstance(v, tuple) else f(v)


def _psum(v):
    out, acc = [], 0
    for x in v:
        acc += x
        out.append(acc)
    return tuple(out)


def _uniq(v):
    return tuple(dict.fromkeys(v))


AA, AS, SA, BOTH = {"A": "A"}, {"A": "S"}, {"S": "A"}, {"A": "A", "S": "S"}
OPS = [
    Op("rev", "⇌", AA, lambda v: v[::-1]),
    Op("rot", "↻1", AA, lambda v: v[1:] + v[:1]),
    Op("drop", "↓1", AA, lambda v: v[1:]),
    Op("sort", "sort", AA, lambda v: tuple(sorted(v))),
    Op("grade", "⍏", AA, lambda v: tuple(sorted(range(len(v)), key=v.__getitem__))),
    Op("uniq", "◴", AA, _uniq),
    Op("psum", "\\+", AA, _psum),
    Op("inc", "+1", BOTH, _elementwise(lambda x: x + 1)),
    Op("dbl", "×2", BOTH, _elementwise(lambda x: 2 * x)),
    Op("neg", "¯", BOTH, _elementwise(lambda x: -x)),
    Op("sum", "∑", AS, sum),
    Op("max", "/↥", AS, lambda v: max(v) if v else ERR),
    Op("min", "/↧", AS, lambda v: min(v) if v else ERR),
    Op("len", "⧻", AS, len),
    Op("first", "⊢", AS, lambda v: v[0] if v else ERR),
    Op("last", "⊣", AS, lambda v: v[-1] if v else ERR),
    Op("iota", "⇡", SA, lambda n: tuple(range(n)) if 0 <= n <= BIG else ERR),
]
NAME = [op.name for op in OPS]
IDX = {op.name: i for i, op in enumerate(OPS)}
Chain = tuple[int, ...]


def show(chain: Chain) -> str:
    return " → ".join(OPS[k].glyph for k in chain) if chain else "·"


def types_along(chain: Chain, start: str) -> list[str]:
    ts = [start]
    for k in chain:
        ts.append(OPS[k].sig[ts[-1]])
    return ts


# ------------------------------------------------------------ enumeration


def enumerate_chains(start: str, bank: tuple, max_len: int):
    """All well-typed pipelines up to max_len with their outputs on the bank."""
    table = {(): (start, bank)}
    frontier: list[Chain] = [()]
    for _ in range(max_len):
        nxt = []
        for chain in frontier:
            t, res = table[chain]
            for k, op in enumerate(OPS):
                if t in op.sig:
                    out = tuple(ERR if v == ERR else op.fn(v) for v in res)
                    table[chain + (k,)] = (op.sig[t], out)
                    nxt.append(chain + (k,))
        frontier = nxt
    return table


def canonical(table):
    """Smallest pipeline in each class of pipelines with identical outputs."""
    rep: dict = {}
    for chain in sorted(table, key=lambda c: (len(c), c)):
        rep.setdefault(table[chain], chain)
    return rep


class UnionFind:
    def __init__(self):
        self.parent: dict = {}

    def find(self, x):
        root = x
        while self.parent.get(root, root) != root:
            root = self.parent[root]
        while self.parent.get(x, x) != root:
            self.parent[x], x = root, self.parent[x]
        return root

    def union(self, a, b):
        a, b = self.find(a), self.find(b)
        if a != b:
            lo, hi = sorted((a, b), key=lambda c: (len(c), c))
            self.parent[hi] = lo


def independent_laws(tables, reps):
    """Laws not derivable from smaller laws by rewriting inside the enumerated universe.

    Candidates are visited smallest first. Each equality u ≡ v is applied, in
    both directions and in every typed context, to every enumerated pipeline
    (bounded congruence closure). A candidate is reported only when the
    equalities seen so far do not already connect its two sides.
    """
    types = {t: {c: types_along(c, t) for c in tables[t]} for t in tables}
    occurrences = defaultdict(list)  # (type at position, sub-pipeline) -> where it occurs
    for t in tables:
        for chain in tables[t]:
            ts = types[t][chain]
            for i in range(len(chain)):
                for j in range(i + 1, len(chain) + 1):
                    occurrences[ts[i], chain[i:j]].append((t, chain, i, j))
    uf = {t: UnionFind() for t in tables}
    laws = []
    candidates = sorted(((len(c), c, t) for t in tables for c in tables[t] if reps[t][tables[t][c]] != c))
    for _, chain, t in candidates:
        target = reps[t][tables[t][chain]]
        holds_at = [u for u in tables if chain in tables[u] and reps[u][tables[u][chain]] == target]
        if uf[t].find(chain) != uf[t].find(target):
            laws.append((chain, target, tuple(holds_at)))
        # Congruence: a derived equality also holds inside every larger pipeline.
        for u in holds_at:
            for home, big, i, j in occurrences[u, chain]:
                uf[home].union(big, big[:i] + target + big[j:])
    return laws


# ------------------------------------------------------------ decidable fragment

STRUCT = {"rev", "rot", "drop"}
SELECT = {"first", "last"}
ELEM = {"inc", "dbl", "neg"}
FRAGMENT = STRUCT | SELECT | ELEM | {"len"}


def normal_form(chain: Chain):
    """(mode, rearrangements in order, affine map a*x + b on the carried values)."""
    mode, struct, a, b = "array", [], 1, 0
    for k in chain:
        name = NAME[k]
        if name in STRUCT or name in SELECT:
            struct.append(name)
            mode = "elem" if name in SELECT else mode
        elif name == "len":
            mode, a, b = "len", 1, 0  # values no longer matter; maps now act on the length
        elif name == "inc":
            b += 1
        elif name == "dbl":
            a, b = 2 * a, 2 * b
        elif name == "neg":
            a, b = -a, -b
    return mode, tuple(struct), (a, b)


def symbolic(struct, n, i):
    """Definedness, output length and source index of a rearrangement pipeline."""
    ok, lens = z3.BoolVal(True), [n]
    for name in struct:
        if name in SELECT:
            ok = z3.And(ok, lens[-1] >= 1)
            lens.append(z3.IntVal(1))
        elif name == "drop":
            lens.append(z3.If(lens[-1] >= 1, lens[-1] - 1, 0))
        else:
            lens.append(lens[-1])
    idx = i
    for name, m in reversed(list(zip(struct, lens))):
        if name == "rev":
            idx = m - 1 - idx
        elif name == "rot":
            idx = z3.If(idx + 1 < m, idx + 1, 0)
        elif name == "drop":
            idx = idx + 1
        elif name == "first":
            idx = z3.IntVal(0)
        elif name == "last":
            idx = m - 1
    return ok, lens[-1], idx


def proved_equal(left: Chain, right: Chain) -> bool:
    """Decide equality of two fragment pipelines for every length and every index."""
    (ml, sl, fl), (mr, sr, fr) = normal_form(left), normal_form(right)
    if ml != mr:
        return False
    n, i = z3.Ints("n i")
    okl, lenl, idxl = symbolic(sl, n, i)
    okr, lenr, idxr = symbolic(sr, n, i)
    solver = z3.Solver()
    solver.add(n >= 0)
    if ml == "len":
        differ = fl[0] * lenl + fl[1] != fr[0] * lenr + fr[1]
    elif fl != fr:
        return False
    else:
        differ = z3.Or(lenl != lenr, z3.And(i >= 0, i < lenl, idxl != idxr))
    solver.add(z3.Or(okl != okr, z3.And(okl, differ)))
    return solver.check() == z3.unsat


def in_fragment(chain: Chain) -> bool:
    return all(NAME[k] in FRAGMENT for k in chain)


# ------------------------------------------------------------ families

PERM = {"rev", "rot", "sort"}
MULTISET = {"sum", "max", "min", "len", "sort"}  # consumers that see only the multiset of elements
IDEMPOTENT = {"max", "min"}
ORDER = {"sort", "max", "min"}
INCREASING = {"inc", "dbl"}
LINEAR = {"dbl", "neg"}
SAME_LENGTH = {"rev", "rot", "sort", "grade", "psum", "inc", "dbl", "neg"}
ALL_FACTS = frozenset({"sorted", "unique", "nonneg", "perm", "iota"})
KEEPS = {
    "rev": {"unique", "nonneg", "perm"},
    "rot": {"unique", "nonneg", "perm"},
    "drop": {"sorted", "unique", "nonneg"},
    "sort": ALL_FACTS,
    "uniq": ALL_FACTS,
    "inc": {"sorted", "unique", "nonneg"},
    "dbl": {"sorted", "unique", "nonneg"},
    "neg": {"unique"},
    "psum": {"nonneg"},
    "grade": set(),
}
NO_OP_WHEN = {"sort": "sorted", "uniq": "unique", "grade": "iota"}


def facts_before(names: list[str]) -> list[frozenset]:
    """A five-bit abstract interpreter: what is known about the value entering each step."""
    out, facts = [], frozenset()
    for name in names:
        out.append(facts)
        if name == "iota":
            facts = ALL_FACTS
            continue
        new = set(facts & KEEPS.get(name, set()))
        if name == "sort":
            new.add("sorted")
            if "perm" in facts:
                new.add("iota")
        elif name == "uniq":
            new.add("unique")
        elif name == "psum" and "nonneg" in facts:
            new.add("sorted")
        elif name == "grade":
            new |= {"unique", "nonneg", "perm"}
            if "sorted" in facts:
                new |= {"sorted", "iota"}
        facts = frozenset(new)
    return out


def family(left: Chain, right: Chain) -> str:
    L, R = [NAME[k] for k in left], [NAME[k] for k in right]
    if in_fragment(left) and in_fragment(right):
        return "index arithmetic"
    known = facts_before(L)
    for d, x in enumerate(L):  # one step removed
        if L[:d] + L[d + 1 :] != R:
            continue
        nxt = L[d + 1] if d + 1 < len(L) else None
        if NO_OP_WHEN.get(x) in known[d]:
            return "a known fact makes a step a no-op"
        if x in PERM and nxt in MULTISET:
            return "consumers of the multiset ignore order"
        if x == "uniq" and nxt in IDEMPOTENT:
            return "idempotent reductions ignore duplicates"
        if x in INCREASING and nxt == "grade":
            return "grade ignores increasing maps"
        if x in SAME_LENGTH and nxt == "len":
            return "length depends only on shape"
        if x in SAME_LENGTH and nxt == "grade" and d + 2 < len(L) and L[d + 2] in {"sum", "max", "min", "len"}:
            return "a permutation's ∑, extremes and ⧻ depend only on n"
    if len(L) == len(R) == 2 and L == R[::-1]:  # two adjacent steps swapped
        maps, rest = set(L) & ELEM, set(L) - ELEM
        if maps and maps <= INCREASING and rest <= ORDER:
            return "order primitives commute with increasing maps"
        if maps and rest == {"uniq"}:
            return "◴ commutes with injective maps"
        if maps and maps <= LINEAR and rest <= {"sum", "psum"}:
            return "∑ and \\+ commute with linear maps"
    if "neg" in L and "neg" in R and (set(L) | set(R)) & {"max", "min", "sort", "grade"}:
        return "negation reverses order"
    if L[-1] in SELECT and "sorted" in known[-1]:
        return "the ends of a sorted array are its extremes"
    if L == ["grade"] * 3 and R == ["grade"]:
        return "the inverse of a permutation is an involution"
    return "other"


# ------------------------------------------------------------ main


def banks():
    rng = random.Random(2026)
    small = [()]
    for n in (1, 2, 3):
        small += [tuple(t) for t in itertools.product((-1, 0, 1, 2), repeat=n)]
    rand = [tuple(rng.randint(-4, 6) for _ in range(rng.randint(4, 8))) for _ in range(60)]
    special = [(0, 1, 2, 3, 4, 5), (5, 4, 3, 2, 1, 0), (3, 3, 3, 3), (1, 10, 100), (0, 1, 0, 1, 1, 0, 0, 1)]
    return tuple(small + rand + special), tuple(range(-8, 31))


def run_chain(chain: Chain, v):
    for k in chain:
        v = ERR if v == ERR else OPS[k].fn(v)
    return v


def retest(laws, trials=4000):
    """Fresh inputs, longer and wider than the ones the laws were found with."""
    rng = random.Random(99)
    arrays = [tuple(rng.randint(-9, 12) for _ in range(rng.randint(0, 14))) for _ in range(trials)]
    scalars = list(range(-40, 200))
    return [all(run_chain(l, v) == run_chain(r, v) for t in ts for v in (arrays if t == "A" else scalars)) for l, r, ts in laws]


def main():
    max_len = int(sys.argv[sys.argv.index("--len") + 1]) if "--len" in sys.argv else 3
    bank_a, bank_s = banks()
    t0 = time.perf_counter()
    tables = {"A": enumerate_chains("A", bank_a, max_len), "S": enumerate_chains("S", bank_s, max_len)}
    reps = {t: canonical(tables[t]) for t in tables}
    reducible = sum(reps["A"][tables["A"][c]] != c for c in tables["A"])
    laws = independent_laws(tables, reps)
    t1 = time.perf_counter()

    untyped = sum(len(OPS) ** k for k in range(max_len + 1))
    print(f"{len(OPS)} primitives, pipelines of length <= {max_len}")
    print(f"  well-typed pipelines on an array input: {len(tables['A']):,} (of {untyped:,} untyped strings)")
    print(f"  distinct behaviours on {len(bank_a)} inputs: {len(reps['A']):,}, so {reducible:,} pipelines equal a smaller one")
    print(f"  independent laws that generate all of those equalities: {len(laws)}   ({t1 - t0:.1f} s)")

    kept = retest(laws)
    print(f"  laws surviving 4,000 fresh, longer inputs: {sum(kept)} of {len(laws)}")
    for (left, right, _), ok in zip(laws, kept):
        if not ok:
            print(f"    refuted on fresh inputs: {show(left)}  ≡  {show(right)}")
    laws = [law for law, ok in zip(laws, kept) if ok]

    # Fragment: every pair that testing calls equal must be provable, and is.
    by_class = defaultdict(list)
    for chain in tables["A"]:
        if in_fragment(chain):
            by_class[tables["A"][chain]].append(chain)
    t0 = time.perf_counter()
    queries = proved = 0
    for members in by_class.values():
        members.sort(key=lambda c: (len(c), c))
        for other in members[1:]:
            queries += 1
            proved += proved_equal(members[0], other)
    heads = [m[0] for m in by_class.values()]
    rng = random.Random(3)
    distinct = sum(not proved_equal(*rng.sample(heads, 2)) for _ in range(300))
    t1 = time.perf_counter()
    frag = sum(len(m) for m in by_class.values())
    print(f"\ndecidable fragment (rearrangements, elementwise maps, length): {frag:,} pipelines in {len(by_class):,} classes")
    print(f"  equal on the bank and proved equal for every length by Z3: {proved:,} of {queries:,}")
    print(f"  300 random pairs from different classes: Z3 separates {distinct}   ({t1 - t0:.1f} s)")
    drop, ln, inc = IDX["drop"], IDX["len"], IDX["inc"]
    assert not proved_equal((drop, ln, inc), (ln,))  # max(n-1, 0) + 1 = n fails at n = 0
    print("  Z3 refutes  ↓1 → ⧻ → +1  ≡  ⧻  (the empty array)")

    groups = defaultdict(list)
    for left, right, ts in laws:
        groups[family(left, right)].append((left, right, ts))
    print("\nindependent laws by the theorem that explains them")
    for g in sorted(groups, key=lambda g: (g == "other", -len(groups[g]))):
        status = "PROVED by Z3" if g == "index arithmetic" else "SAMPLED" if g == "other" else "SAMPLED, instance of a named rule"
        print(f"  {g}: {len(groups[g])}   [{status}]")
        limit = None if "--all" in sys.argv or g == "other" else 5
        for left, right, ts in groups[g][:limit]:
            note = "" if "A" in ts else "   (scalar input)"
            print(f"      {show(left):<22} ≡  {show(right)}{note}")
    for left, right, ts in groups.get("index arithmetic", []):
        assert "A" not in ts or proved_equal(left, right), (left, right)


if __name__ == "__main__":
    main()
