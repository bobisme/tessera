#!/usr/bin/env -S uv run --python 3.12
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Observer-quotiented e-graphs: contextual equivalence without leakage.

Claims under test (notes/brainstorm.md, part five — "Observers are quotients"):

1. Many rewrite laws are consumer-producer pairs (reverse->sum = sum,
   sort->max = max, dedup->max = max, mul3->len = len, wrap64->sum_mod = sum_mod).
   Factoring them through an observer lattice O (Exact > Multiset > Set > Length > Dead,
   and Exact > Mod64 > Dead for integers) collapses O(M * N) pairwise rules into
   O(M + N) local declarations: each operator declares its backward observer map
   f# : O -> O and the coarsest quotient at which it acts as the identity.
2. In an observer-quotiented e-graph, equivalences are indexed by observer q in O:
   u ==_q v. Congruence fires as: u ==_{f#(q)} v  ==>  f(u) ==_q f(v).
   Monotonicity propagates downward: q1 >= q2 and u ==_{q1} v  ==>  u ==_{q2} v.
3. No leakage on shared DAGs (part three's open problem): merging unstable_top3
   and stable_top3 under Multiset lets a product branch pick the cheaper unstable
   selection while a sibling pin on the ordered prefix (Exact) stays untouched.
   When a single materialized node must serve two consumers (q1, q2), its required
   observer is their lattice join q1 |_| q2.
4. Seam (error observability): under Length, a total map (+1, *3) is equivalent to
   identity, whereas a partial map (div0, take3) is NOT unless error-observability
   is kept separate or the operation is proved total.

Run:  python3 verification/14_observer_egraph.py
"""

from __future__ import annotations

import itertools
import random
from collections import Counter
from dataclasses import dataclass

# --- Observer lattice for integer sequences ----------------------------------
# Genuine non-linear lattice (diamond!):
#
#          Exact
#            |
#         Multiset
#          /    \
#        Set   Length
#          \    /
#         NonEmpty
#            |
#          Dead    (same defined/error status)
#
# Set and Length are INCOMPARABLE:
#   dedup preserves Set (and NonEmpty, Dead) but NOT Length.
#   mul3 / add1 preserve Length (and NonEmpty, Dead) but NOT Set.
#   rev / sort / rot1 preserve Multiset (hence Set, Length, NonEmpty, Dead).

SEQ_OBS = ("Dead", "NonEmpty", "Set", "Length", "Multiset", "Exact")
SEQ_LE_PAIRS = {
    ("Dead", "Dead"), ("Dead", "NonEmpty"), ("Dead", "Set"), ("Dead", "Length"), ("Dead", "Multiset"), ("Dead", "Exact"),
    ("NonEmpty", "NonEmpty"), ("NonEmpty", "Set"), ("NonEmpty", "Length"), ("NonEmpty", "Multiset"), ("NonEmpty", "Exact"),
    ("Set", "Set"), ("Set", "Multiset"), ("Set", "Exact"),
    ("Length", "Length"), ("Length", "Multiset"), ("Length", "Exact"),
    ("Multiset", "Multiset"), ("Multiset", "Exact"),
    ("Exact", "Exact"),
}


def seq_le(a: str, b: str) -> bool:
    """a <= b means a observes LESS (is coarser) than b."""
    return (a, b) in SEQ_LE_PAIRS


def seq_join(a: str, b: str) -> str:
    """Least upper bound in the sequence observer lattice."""
    if seq_le(a, b):
        return b
    if seq_le(b, a):
        return a
    # The only incomparable pair is {Set, Length}, whose join in this lattice is Multiset.
    return "Multiset"


SCALAR_OBS = ("SDead", "SMod64", "SExact")
SCALAR_LE_PAIRS = {
    ("SDead", "SDead"), ("SDead", "SMod64"), ("SDead", "SExact"),
    ("SMod64", "SMod64"), ("SMod64", "SExact"),
    ("SExact", "SExact"),
}


def obs_le(a: str, b: str) -> bool:
    return (a, b) in SEQ_LE_PAIRS or (a, b) in SCALAR_LE_PAIRS


def obs_eq(q: str, a, b) -> bool:
    """Concrete semantic equivalence modulo observer q (strict on errors)."""
    if a is None or b is None:
        return a is b  # errors are always observable!
    if q == "Dead" or q == "SDead":
        return True
    if q == "NonEmpty":
        return (len(a) > 0) == (len(b) > 0)
    if q == "Exact" or q == "SExact":
        return a == b
    if q == "Multiset":
        return Counter(a) == Counter(b)
    if q == "Set":
        return set(a) == set(b)
    if q == "Length":
        return len(a) == len(b)
    if q == "SMod64":
        return (a & ((1 << 64) - 1)) == (b & ((1 << 64) - 1))
    raise ValueError(q)


# --- Reference semantics of primitives ---------------------------------------
MASK64 = (1 << 64) - 1


def eval_op(op: str, val):
    if val is None:
        return None
    if op == "rev":
        return tuple(reversed(val))
    if op == "rot1":
        return val[1:] + val[:1] if val else ()
    if op == "sort":
        return tuple(sorted(val))
    if op == "dedup":
        return tuple(dict.fromkeys(val))
    if op == "add1":
        return tuple(x + 1 for x in val)
    if op == "mul3":
        return tuple(x * 3 for x in val)
    if op == "wrap64":
        return tuple(((x + (1 << 63)) & MASK64) - (1 << 63) for x in val)
    if op == "div2_unsafe":
        # Partial: fails if any element is 0 (models 100 // x)
        if any(x == 0 for x in val):
            return None
        return tuple(100 // x for x in val)
    if op == "stable_top3":
        if len(val) < 3:
            return None
        counts = Counter(val)
        first = {}
        for i, x in enumerate(val):
            first.setdefault(x, i)
        keys = sorted(counts, key=lambda k: (-counts[k], first[k]))
        return tuple(keys[:3]) if len(keys) >= 3 else None
    if op == "unstable_top3":
        # Breaks ties by ascending value — cheaper when no first-seen index is kept,
        # equal to stable_top3 ONLY when no tie crosses the cutoff (we guard it with
        # tie_free_top3 below, or test it on tie-free inputs).
        if len(val) < 3:
            return None
        counts = Counter(val)
        keys = sorted(counts, key=lambda k: (-counts[k], k))
        return tuple(keys[:3]) if len(keys) >= 3 else None
    if op == "sum":
        return sum(val)
    if op == "prod":
        out = 1
        for x in val:
            out *= x
        return out
    if op == "max":
        return max(val) if val else None
    if op == "min":
        return min(val) if val else None
    if op == "len":
        return len(val)
    if op == "s_wrap64":
        return ((val + (1 << 63)) & MASK64) - (1 << 63)
    if op == "s_add1":
        return val + 1
    if op == "s_mul3":
        return val * 3
    raise ValueError(op)


def eval_pipe(pipe: tuple[str, ...], x):
    v = x
    for op in pipe:
        v = eval_op(op, v)
    return v


# --- Local declarations: O(M + N) instead of O(M * N) ------------------------
# Each op declares:
#   1. backward(q): coarsest input observer determining output modulo q
#   2. id_at: coarsest observer at which op(x) ==_q x (if total!)
#   3. cost: abstract execution cost for extraction

BACKWARD: dict[str, dict[str, str]] = {
    # Seq -> Seq (strict error semantics: Dead means "same defined/error status")
    "rev": {q: q for q in SEQ_OBS},
    "rot1": {q: q for q in SEQ_OBS},
    "sort": {q: q for q in SEQ_OBS},
    "dedup": {
        "Dead": "Dead",
        "NonEmpty": "NonEmpty",
        "Length": "Set",
        "Set": "Set",
        "Multiset": "Set",
        "Exact": "Exact",
    },
    "add1": {q: q for q in SEQ_OBS},
    "mul3": {q: q for q in SEQ_OBS},
    "wrap64": {
        "Dead": "Dead",
        "NonEmpty": "NonEmpty",
        "Length": "Length",
        "Set": "Set",
        "Multiset": "Multiset",
        "Exact": "Exact",
    },
    # Partial: fails iff 0 in xs. Set determines 0-membership; Multiset determines both len and 0-membership!
    "div2_unsafe": {
        "Dead": "Set",
        "NonEmpty": "Set",
        "Length": "Multiset",
        "Set": "Set",
        "Multiset": "Multiset",
        "Exact": "Exact",
    },
    # Partial: fails iff fewer than 3 distinct keys (determined by Set).
    # Because ties break by first appearance, even the SET of top-3 keys depends on Exact input order!
    "stable_top3": {
        "Dead": "Set",
        "NonEmpty": "Set",
        "Length": "Set",
        "Set": "Exact",
        "Multiset": "Exact",
        "Exact": "Exact",
    },
    "unstable_top3": {
        "Dead": "Set",
        "NonEmpty": "Set",
        "Length": "Set",
        "Set": "Multiset",
        "Multiset": "Multiset",
        "Exact": "Multiset",
    },
    # Seq -> Scalar
    "sum": {"SDead": "Dead", "SMod64": "Multiset", "SExact": "Multiset"},
    "prod": {"SDead": "Dead", "SMod64": "Multiset", "SExact": "Multiset"},
    # Partial: max/min fail iff empty (determined by NonEmpty!).
    "max": {"SDead": "NonEmpty", "SMod64": "Set", "SExact": "Set"},
    "min": {"SDead": "NonEmpty", "SMod64": "Set", "SExact": "Set"},
    "len": {"SDead": "Dead", "SMod64": "Length", "SExact": "Length"},
    # Scalar -> Scalar
    "s_wrap64": {"SDead": "SDead", "SMod64": "SMod64", "SExact": "SExact"},
    "s_add1": {"SDead": "SDead", "SMod64": "SMod64", "SExact": "SExact"},
    "s_mul3": {"SDead": "SDead", "SMod64": "SMod64", "SExact": "SExact"},
}

# Total quotient identities: op(x) ==_q x for every q <= id_at
# Note: div2_unsafe is intentionally omitted here because it is partial!
ID_AT: dict[str, str] = {
    "rev": "Multiset",
    "rot1": "Multiset",
    "sort": "Multiset",
    "dedup": "Set",
    "add1": "Length",
    "mul3": "Length",
    "wrap64": "Length",  # preserves length, NOT multiset of exact ints
    "s_wrap64": "SMod64",
}

OP_COST: dict[str, float] = {
    "rev": 10.0,
    "rot1": 10.0,
    "sort": 200.0,
    "dedup": 80.0,
    "add1": 15.0,
    "mul3": 15.0,
    "wrap64": 5.0,
    "div2_unsafe": 25.0,
    "stable_top3": 120.0,
    "unstable_top3": 35.0,
    "sum": 15.0,
    "prod": 15.0,
    "max": 15.0,
    "min": 15.0,
    "len": 1.0,
    "s_wrap64": 1.0,
    "s_add1": 1.0,
    "s_mul3": 1.0,
}

# --- Observer-Quotiented E-Graph ---------------------------------------------


class UnionFind:
    def __init__(self) -> None:
        self.parent: dict[int, int] = {}

    def add(self, x: int) -> None:
        self.parent.setdefault(x, x)

    def find(self, x: int) -> int:
        while self.parent[x] != x:
            self.parent[x] = self.parent[self.parent[x]]
            x = self.parent[x]
        return x

    def union(self, a: int, b: int) -> bool:
        ra, rb = self.find(a), self.find(b)
        if ra == rb:
            return False
        if ra < rb:
            self.parent[rb] = ra
        else:
            self.parent[ra] = rb
        return True


@dataclass(frozen=True)
class ENode:
    op: str
    args: tuple[int, ...]  # canonical node IDs (term IDs, not flattened across observers)
    sort_kind: str  # "seq" or "scalar"


class ObserverEGraph:
    """E-graph maintaining one congruence relation per observer in O.

    Equivalence at observer q is stored in uf[q].
    Invariants maintained to fixpoint:
      1. Monotonicity: if u ==_{q1} v and q2 <= q1, then u ==_{q2} v.
      2. Quotient Congruence: for nodes f(a1,..) and f(b1,..),
         if for all i, ai ==_{f#(q)} bi, then f(a) ==_q f(b).
      3. Quotient Identities: if op is declared identity at q0, then
         op(x) ==_q x for all q <= q0.
      4. Conditional Quotient Merges: e.g. unstable_top3(x) ==_Multiset stable_top3(x)
         when tie-set fits inside top-k (never leaked to Exact!).
    """

    def __init__(self) -> None:
        self.nodes: list[ENode] = []
        self.node_id: dict[ENode, int] = {}
        self.uf: dict[str, UnionFind] = {q: UnionFind() for q in (*SEQ_OBS, *SCALAR_OBS)}
        self.extra_merges: list[tuple[int, int, str]] = []

    def add(self, op: str, args: tuple[int, ...], sort_kind: str) -> int:
        node = ENode(op, args, sort_kind)
        if node in self.node_id:
            return self.node_id[node]
        nid = len(self.nodes)
        self.nodes.append(node)
        self.node_id[node] = nid
        obs_list = SEQ_OBS if sort_kind == "seq" else SCALAR_OBS
        for q in obs_list:
            self.uf[q].add(nid)
        return nid

    def merge(self, a: int, b: int, q: str) -> bool:
        """Merge a and b at observer q AND every coarser observer q' <= q."""
        obs_list = SEQ_OBS if q in SEQ_OBS else SCALAR_OBS
        changed = False
        for q2 in obs_list:
            if obs_le(q2, q):
                if self.uf[q2].union(a, b):
                    changed = True
        return changed

    def equiv(self, a: int, b: int, q: str) -> bool:
        return self.uf[q].find(a) == self.uf[q].find(b)

    def saturate(self) -> int:
        """Close under quotient identities, extra merges, and observer congruence."""
        rounds = 0
        changed = True
        while changed:
            changed = False
            rounds += 1
            # 1. Local quotient identities: op(x) ==_{id_at} x
            for nid, node in enumerate(self.nodes):
                if node.op in ID_AT and len(node.args) == 1:
                    if self.merge(nid, node.args[0], ID_AT[node.op]):
                        changed = True
            # 2. Extra conditional merges (e.g. unstable_top3 ==_Multiset stable_top3)
            for a, b, q in self.extra_merges:
                if self.merge(a, b, q):
                    changed = True
            # 3. Observer-indexed congruence
            by_op: dict[tuple[str, str], list[int]] = {}
            for nid, node in enumerate(self.nodes):
                if node.args:
                    by_op.setdefault((node.op, node.sort_kind), []).append(nid)
            for (op, kind), ids in by_op.items():
                if op not in BACKWARD:
                    continue
                obs_list = SEQ_OBS if kind == "seq" else SCALAR_OBS
                for q in obs_list:
                    in_q = BACKWARD[op][q]
                    buckets: dict[tuple[int, ...], int] = {}
                    for nid in ids:
                        sig = tuple(self.uf[in_q].find(a) for a in self.nodes[nid].args)
                        if sig in buckets:
                            if self.merge(nid, buckets[sig], q):
                                changed = True
                        else:
                            buckets[sig] = nid
        return rounds

    def extract(self, root: int, q: str) -> tuple[float, tuple[str, ...]]:
        """Extract minimum-cost pipeline equivalent to `root` modulo observer `q`."""
        # Simple bottom-up DP over (class_at_q)
        obs_all = (*SEQ_OBS, *SCALAR_OBS)
        best: dict[tuple[str, int], tuple[float, tuple[str, ...]]] = {}
        # Seed variables
        for nid, node in enumerate(self.nodes):
            if not node.args:
                obs_list = SEQ_OBS if node.sort_kind == "seq" else SCALAR_OBS
                for obs in obs_list:
                    rep = self.uf[obs].find(nid)
                    best[(obs, rep)] = (0.0, ())
        changed = True
        while changed:
            changed = False
            for nid, node in enumerate(self.nodes):
                if not node.args or node.op not in BACKWARD:
                    continue
                obs_list = SEQ_OBS if node.sort_kind == "seq" else SCALAR_OBS
                for obs in obs_list:
                    in_obs = BACKWARD[node.op][obs]
                    arg_rep = self.uf[in_obs].find(node.args[0])
                    if (in_obs, arg_rep) not in best:
                        continue
                    c_arg, p_arg = best[(in_obs, arg_rep)]
                    cand = (c_arg + OP_COST[node.op], p_arg + (node.op,))
                    rep = self.uf[obs].find(nid)
                    if (obs, rep) not in best or cand[0] < best[(obs, rep)][0]:
                        best[(obs, rep)] = cand
                        changed = True
        return best[(q, self.uf[q].find(root))]


def build_pipe(eg: ObserverEGraph, x: int, pipe: tuple[str, ...]) -> int:
    cur = x
    kind = "seq"
    for op in pipe:
        kind = "scalar" if op in ("sum", "prod", "max", "min", "len", "s_wrap64", "s_add1", "s_mul3") else "seq"
        cur = eg.add(op, (cur,), kind)
    return cur


# --- Verification 1: Soundness of BACKWARD and ID_AT on random arrays --------
def check_local_laws():
    rng = random.Random(2026)
    arrays = [tuple(rng.randint(-5, 5) for _ in range(rng.randint(0, 7))) for _ in range(400)]
    # Check ID_AT soundness
    for op, q0 in ID_AT.items():
        if op.startswith("s_"):
            for x in range(-50, 51):
                assert obs_eq(q0, eval_op(op, x), x), (op, q0, x)
            continue
        for arr in arrays:
            assert obs_eq(q0, eval_op(op, arr), arr), (op, q0, arr)

    # Check BACKWARD soundness: a ==_{f#(q)} b ==> f(a) ==_q f(b)
    # Generate pairs that agree at each observer level
    checked_pairs = 0
    for op, bmap in BACKWARD.items():
        if op.startswith("s_"):
            scalars = [rng.randint(-(1 << 70), 1 << 70) for _ in range(60)]
            for q, in_q in bmap.items():
                for a in scalars:
                    b = a if in_q == "SExact" else (a + (1 << 64) if in_q == "SMod64" else rng.randint(-100, 100))
                    assert obs_eq(in_q, a, b)
                    assert obs_eq(q, eval_op(op, a), eval_op(op, b)), (op, q, in_q, a, b)
                    checked_pairs += 1
            continue
        for q, in_q in bmap.items():
            for arr in arrays[:100]:
                if in_q == "Exact":
                    arr2 = arr
                elif in_q == "Multiset":
                    tmp = list(arr)
                    rng.shuffle(tmp)
                    arr2 = tuple(tmp)
                elif in_q == "Set":
                    uniq = list(dict.fromkeys(arr))
                    arr2 = tuple(uniq + (rng.choices(uniq, k=rng.randint(0, 3)) if uniq else []))
                    tmp = list(arr2)
                    rng.shuffle(tmp)
                    arr2 = tuple(tmp)
                elif in_q == "Length":
                    arr2 = tuple(rng.randint(-5, 5) for _ in range(len(arr)))
                elif in_q == "NonEmpty":
                    arr2 = () if not arr else tuple(rng.randint(-5, 5) for _ in range(rng.randint(1, 6)))
                else:
                    arr2 = tuple(rng.randint(-5, 5) for _ in range(rng.randint(0, 6)))
                assert obs_eq(in_q, arr, arr2)
                assert obs_eq(q, eval_op(op, arr), eval_op(op, arr2)), (op, q, in_q, arr, arr2)
                checked_pairs += 1
    print(f"1. Local observer laws sound on {checked_pairs:,} random input pairs across {len(BACKWARD)} primitives.")


# --- Verification 2: O(M + N) derives all M * N pairwise consumer-producer laws
def check_rule_collapse():
    producers = ["rev", "rot1", "sort", "dedup", "add1", "mul3", "wrap64"]
    consumers = ["sum", "prod", "max", "min", "len"]
    # Also test two-step prefixes like rev -> sort -> sum, dedup -> rev -> max, etc.
    rng = random.Random(7)
    bank = [tuple(rng.randint(-4, 4) for _ in range(rng.randint(1, 6))) for _ in range(200)]

    eg = ObserverEGraph()
    x = eg.add("xs", (), "seq")
    pipe_ids: dict[tuple[str, ...], int] = {}
    for c in consumers:
        pipe_ids[(c,)] = build_pipe(eg, x, (c,))
        for p in producers:
            pipe_ids[(p, c)] = build_pipe(eg, x, (p, c))
        for p1, p2 in itertools.product(producers, repeat=2):
            pipe_ids[(p1, p2, c)] = build_pipe(eg, x, (p1, p2, c))
    eg.saturate()

    derived_single = 0
    derived_double = 0
    for pipe, nid in pipe_ids.items():
        c = pipe[-1]
        base = pipe_ids[(c,)]
        if len(pipe) == 2 and eg.equiv(nid, base, "SExact"):
            derived_single += 1
            for arr in bank:
                assert eval_pipe(pipe, arr) == eval_pipe((c,), arr), (pipe, arr)
        elif len(pipe) == 3 and eg.equiv(nid, base, "SExact"):
            derived_double += 1
            for arr in bank:
                assert eval_pipe(pipe, arr) == eval_pipe((c,), arr), (pipe, arr)

    # Check extraction on messy pipelines:
    messy = build_pipe(eg, x, ("rev", "sort", "dedup", "max"))
    messy_len = build_pipe(eg, x, ("rev", "sort", "mul3", "len"))
    messy_sum = build_pipe(eg, x, ("rev", "sort", "mul3", "sum"))
    messy_dedup_len = build_pipe(eg, x, ("rev", "dedup", "len"))
    eg.saturate()

    cost_before = sum(OP_COST[op] for op in ("rev", "sort", "dedup", "max"))
    cost_after, best_plan = eg.extract(messy, "SExact")
    assert best_plan == ("max",)
    _, best_len = eg.extract(messy_len, "SExact")
    assert best_len == ("len",)
    _, best_sum = eg.extract(messy_sum, "SExact")
    assert best_sum == ("mul3", "sum")
    _, best_dedup_len = eg.extract(messy_dedup_len, "SExact")
    # rev -> dedup -> len: len needs Length, dedup#(Length) = Set, rev ==_Set id -> dedup -> len!
    # Does NOT drop dedup!
    assert best_dedup_len == ("dedup", "len")

    print(
        f"2. Rule collapse: {len(ID_AT)} local quotient identities derived "
        f"{derived_single} single-step and {derived_double} two-step elimination laws "
        f"(all verified on {len(bank)} arrays)."
    )
    print(f"   rev -> sort -> dedup -> max   ==>  {' -> '.join(best_plan)}  (cost {cost_before:.0f} -> {cost_after:.0f})")
    print(f"   rev -> sort -> mul3 -> len    ==>  {' -> '.join(best_len)}")
    print(f"   rev -> sort -> mul3 -> sum    ==>  {' -> '.join(best_sum)}")


# --- Verification 3: Shared DAG with pinned observations (no leakage!) -------
def check_no_leakage():
    """Day 1 scenario from Part 3:
    Shared input xs feeds:
      branch A (most.keys[0:3]): pinned at Exact
      branch B (most.product):   observed through prod (so Multiset)
    Suppose the tie-cutoff check passes (r == |T|, so stable_top3 and unstable_top3
    return the SAME multiset of keys, though possibly in different order!).
    Merge stable_top3(xs) ==_Multiset unstable_top3(xs).
    Verify:
      - Under Multiset (and therefore under prod at SExact), both are equivalent
        and extraction picks unstable_top3 -> prod (cost 50 vs 135).
      - Under Exact (pinned ordered prefix), they are NOT equivalent, so extraction
        keeps stable_top3 (cost 120) — ZERO leakage!
      - If a shared buffer must feed BOTH pins simultaneously, its observer is
        Exact |_| Multiset = Exact, forcing stable_top3 (or splitting into two plans).
    """
    eg = ObserverEGraph()
    xs = eg.add("xs", (), "seq")
    s_top = eg.add("stable_top3", (xs,), "seq")
    u_top = eg.add("unstable_top3", (xs,), "seq")
    s_prod = eg.add("prod", (s_top,), "scalar")
    u_prod = eg.add("prod", (u_top,), "scalar")

    # Guarded merge ONLY in Multiset (never Exact!)
    eg.extra_merges.append((s_top, u_top, "Multiset"))
    eg.saturate()

    assert eg.equiv(s_top, u_top, "Multiset"), "should agree as multisets"
    assert not eg.equiv(s_top, u_top, "Exact"), "MUST NOT leak into Exact!"
    assert eg.equiv(s_prod, u_prod, "SExact"), "prod observes Multiset, so products are SExact-equal"

    c_prod, p_prod = eg.extract(s_prod, "SExact")
    c_keys, p_keys = eg.extract(s_top, "Exact")
    assert p_prod == ("unstable_top3", "prod")
    assert p_keys == ("stable_top3",)
    assert seq_join("Exact", "Multiset") == "Exact"

    # Concrete input where r == |T|: [5, 5, 2, 2, 3, 3, 1, 7]
    sample = (5, 5, 2, 2, 3, 3, 1, 7)
    s_out = eval_op("stable_top3", sample)
    u_out = eval_op("unstable_top3", sample)
    assert s_out == (5, 2, 3) and u_out == (2, 3, 5)
    assert s_out != u_out  # different ordered prefixes!
    assert eval_op("prod", s_out) == eval_op("prod", u_out) == 30  # identical product!

    print("3. Shared-DAG pin isolation (part three's leakage problem):")
    print(f"   sample {list(sample)}: stable={list(s_out)} vs unstable={list(u_out)}")
    print(f"   pinned product (SExact):       {' -> '.join(p_prod)}  (cost {c_prod:.0f})")
    print(f"   pinned ordered prefix (Exact): {' -> '.join(p_keys)}  (cost {c_keys:.0f}, zero leakage)")
    print(f"   shared join Exact |_| Multiset = {seq_join('Exact', 'Multiset')}")


# --- Verification 4: Scalar wrapping observer (Mod64) ------------------------
def check_wrapping_observer():
    eg = ObserverEGraph()
    xs = eg.add("xs", (), "seq")
    s1 = eg.add("sum", (xs,), "scalar")
    w1 = eg.add("s_wrap64", (s1,), "scalar")
    m1 = eg.add("s_mul3", (w1,), "scalar")
    w2 = eg.add("s_wrap64", (m1,), "scalar")
    # Compare with sum -> s_mul3 -> s_wrap64 (dropping the inner wrap64!)
    m_clean = eg.add("s_mul3", (s1,), "scalar")
    w_clean = eg.add("s_wrap64", (m_clean,), "scalar")
    eg.saturate()

    # Inside SMod64, the inner wrap disappears, and at the outer SMod64 boundary
    # (or wrapped output), both match modulo SMod64!
    assert eg.equiv(w1, s1, "SMod64")
    assert not eg.equiv(w1, s1, "SExact")
    assert eg.equiv(m1, m_clean, "SMod64")
    assert not eg.equiv(m1, m_clean, "SExact")
    # Check concrete counterexample at SExact: sum = 2^63 overflows wrap64
    big = (1 << 63,)
    assert eval_pipe(("sum", "s_wrap64", "s_mul3"), big) != eval_pipe(("sum", "s_mul3"), big)
    assert obs_eq("SMod64", eval_pipe(("sum", "s_wrap64", "s_mul3"), big), eval_pipe(("sum", "s_mul3"), big))
    print("4. Wrapping arithmetic as SMod64 observer: inner wrap eliminated under SMod64, kept under SExact.")


# --- Verification 5: Error observability seam --------------------------------
def check_error_seam():
    """Strict error semantics in the observer lattice:
    - div2_unsafe is partial (fails if 0 in xs), so div2_unsafe !=_Length id:
      div2_unsafe -> len CANNOT drop div2_unsafe.
    - Yet div2_unsafe#(Length) = Multiset and div2_unsafe#(Set) = Set, so:
      rev -> div2_unsafe -> len  ==>  div2_unsafe -> len  (valid!)
      dedup -> div2_unsafe -> max ==> div2_unsafe -> max  (valid!)
    """
    arr = (1, 0, 2)
    assert eval_pipe(("div2_unsafe", "len"), arr) is None
    assert eval_pipe(("len",), arr) == 3

    eg = ObserverEGraph()
    x = eg.add("xs", (), "seq")
    p_unsafe = build_pipe(eg, x, ("div2_unsafe", "len"))
    p_len = build_pipe(eg, x, ("len",))
    p_rev_unsafe = build_pipe(eg, x, ("rev", "div2_unsafe", "len"))
    p_dedup_max = build_pipe(eg, x, ("dedup", "div2_unsafe", "max"))
    p_max = build_pipe(eg, x, ("div2_unsafe", "max"))
    eg.saturate()

    assert not eg.equiv(p_unsafe, p_len, "SExact"), "must NOT drop partial div2_unsafe!"
    assert eg.equiv(p_rev_unsafe, p_unsafe, "SExact"), "rev preserves length and 0-membership"
    assert eg.equiv(p_dedup_max, p_max, "SExact"), "dedup preserves set and 0-membership"
    _, best_rev = eg.extract(p_rev_unsafe, "SExact")
    _, best_dedup = eg.extract(p_dedup_max, "SExact")
    assert best_rev == ("div2_unsafe", "len")
    assert best_dedup == ("div2_unsafe", "max")
    print("5. Error seam confirmed under strict error semantics:")
    print("   div2_unsafe -> len          kept intact (fails on [1, 0, 2] unlike len)")
    print(f"   rev -> div2_unsafe -> len   ==>  {' -> '.join(best_rev)}  (div2_unsafe#(Length) = Multiset)")
    print(f"   dedup -> div2_unsafe -> max ==>  {' -> '.join(best_dedup)}  (div2_unsafe#(Set) = Set)")


def main():
    check_local_laws()
    check_rule_collapse()
    check_no_leakage()
    check_wrapping_observer()
    check_error_seam()


if __name__ == "__main__":
    main()
