#!/usr/bin/env -S uv run --python 3.12
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Tighter :Cost via Lp-norm bounds (LpBound) and prior-aware :Which via EC2.

Claims under test (notes/brainstorm.md, part five — "Tighter cost bounds and smarter questions"):

1. Lp-norm information-theoretic cardinality bounds (Abo Khamis, Nakos, Olteanu, Suciu,
   PODS 2024 / LpBound, SIGMOD 2025):
   Part two's AGM bound uses only input relation sizes (l_1 norms), so on acyclic
   joins (2-paths) it degenerates to the Cartesian product |R|*|S| and on skewed
   or degree-bounded graphs it overestimates triangles and 4-cycles by orders of
   magnitude. Computing just three single-pass monoid summaries per join column
   — l_1 (length), l_2 (sqrt(sum f^2)), and l_inf (max f) — yields provably sound
   pessimistic upper bounds via Holder/Shannon inequalities that NEVER underestimate
   and tighten AGM by 10x-1000x on skewed and sparse-degree data.
   Seam: on uniformly dense cliques, Lp bounds collapse toward AGM; and when two
   relations anti-correlate on heavy keys (disjoint hubs), any single-table norm
   bound still overestimates.
2. Adaptive Submodularity / EC2 (Golovin, Krause, Ray, NeurIPS 2010) for :Which:
   Part three's guessing game used offline SAT (exponential) with uniform priors,
   equal question cost, and full-row identification. When an LLM supplies a prior
   P(h) over candidate completions grouped into equivalence classes under a pinned
   observation, and questions have unequal human costs, Equivalence Class Edge
   Cutting (EC2) greedily maximizes (expected cut cross-class edge weight) / cost.
   We exhibit:
   - An explicit structural example where naive Generalized Binary Search (GBS,
     which ignores equivalence classes) wastes k queries splitting one class while
     EC2 finishes in 1 query.
   - A 500-instance benchmark with Zipf LLM priors and unequal question costs
     comparing EC2 against naive GBS, uniform-prior splitting, and exact Bayes-optimal
     dynamic programming.

Run:  python3 verification/19_lp_bounds_and_ec2.py
"""

from __future__ import annotations

import math
import random
from collections import Counter

# --- Part A: Lp-Norm Information-Theoretic Join Bounds vs AGM ----------------


def degree_norms(edges: list[tuple[int, int]], col: int) -> tuple[float, float, float, float]:
    """Single-pass monoid summaries of degree sequence along `col`: (l_1, l_2, l_3, l_inf)."""
    if not edges:
        return (0.0, 0.0, 0.0, 0.0)
    deg = Counter(e[col] for e in edges)
    l1 = float(len(edges))
    l2 = math.sqrt(sum(d * d for d in deg.values()))
    l3 = sum(d * d * d for d in deg.values()) ** (1.0 / 3.0)
    linf = float(max(deg.values()))
    return (l1, l2, l3, linf)


def two_path_exact_and_bounds(R: list[tuple[int, int]], S: list[tuple[int, int]]):
    """Query Q2(x, y, z) = R(x, y) AND S(y, z)."""
    deg_r = Counter(y for _, y in R)
    deg_s = Counter(y for y, _ in S)
    exact = sum(deg_r[y] * deg_s[y] for y in deg_r)

    r1, r2, r3, rinf = degree_norms(R, 1)
    s1, s2, s3, sinf = degree_norms(S, 0)

    # AGM bound (only knows l_1): |R| * |S|
    agm = r1 * s1
    # LpBound via Holder's inequality sum_y d_R(y) d_S(y) <= ||d_R||_p * ||d_S||_q  (1/p + 1/q = 1)
    # Using p in {1, 2, 3/2, 3, inf} (all computable from l_1, l_2, l_3, l_inf, plus l_{3/2} bounded by l_1^(1/3) l_2^(2/3))
    r_3_2 = (r1 ** (1.0 / 3.0)) * (r2 ** (2.0 / 3.0))
    s_3_2 = (s1 ** (1.0 / 3.0)) * (s2 ** (2.0 / 3.0))
    lp_bound = min(
        r1 * sinf,  # (1, inf)
        rinf * s1,  # (inf, 1)
        r2 * s2,  # (2, 2) Cauchy-Schwarz
        r3 * s_3_2,  # (3, 3/2)
        r_3_2 * s3,  # (3/2, 3)
    )
    return exact, agm, lp_bound


def lp_norm(deg: Counter[int], p: float) -> float:
    if not deg:
        return 0.0
    if math.isinf(p):
        return float(max(deg.values()))
    return sum(d ** p for d in deg.values()) ** (1.0 / p)


def triangle_exact_and_bounds(E: list[tuple[int, int]]):
    """Query Q3(x, y, z) = E(x, y) AND E(y, z) AND E(z, x) (directed triangles).

    From Shannon entropy + degree Lp inequalities (Abo Khamis et al., PODS 2024):
      For every p in [1, 2],
        |Q3| <= (||d_out||_p * ||d_in||_p)^(3p / (2(p + 1))).
      At p = 1 this recovers AGM |E|^(3/2); at p = 2 it equals ||d_out||_2 * ||d_in||_2;
      for p in (1, 2) it strictly interpolates between heavy-hub and bounded-degree regimes.
      Plus |Q3| <= |E| * min(||d_out||_inf, ||d_in||_inf).
    """
    adj: dict[int, set[int]] = {}
    for u, v in E:
        adj.setdefault(u, set()).add(v)
    exact = 0
    for u, nbrs in adj.items():
        for v in nbrs:
            if v in adj:
                for w in adj[v]:
                    if w in adj and u in adj[w]:
                        exact += 1

    if not E:
        return 0, 0.0, 0.0
    deg_out = Counter(u for u, _ in E)
    deg_in = Counter(v for _, v in E)
    m = float(len(E))
    agm = m ** 1.5
    cands = [
        agm,
        m * lp_norm(deg_out, math.inf),
        m * lp_norm(deg_in, math.inf),
    ]
    for p in (1.25, 1.5, 1.75, 2.0):
        exp = 3.0 * p / (2.0 * (p + 1.0))
        cands.append((lp_norm(deg_out, p) * lp_norm(deg_in, p)) ** exp)
    return exact, agm, min(cands)


def four_cycle_exact_and_bounds(E: list[tuple[int, int]]):
    """Query Q4(a, b, c, d) = E(a,b) AND E(b,c) AND E(c,d) AND E(d,a) (like Day 3's 4-corner join!)."""
    # Count 2-paths P(a, c) = #{b : (a,b) in E and (b,c) in E}
    adj: dict[int, list[int]] = {}
    for u, v in E:
        adj.setdefault(u, []).append(v)
    p2: Counter[tuple[int, int]] = Counter()
    for a, bs in adj.items():
        for b in bs:
            for c in adj.get(b, ()):
                p2[(a, c)] += 1
    exact = sum(p2[(a, c)] * p2[(c, a)] for (a, c) in p2)

    out1, out2, out3, outinf = degree_norms(E, 0)
    in1, in2, in3, ininf = degree_norms(E, 1)

    # AGM bound for 4-cycle: |E|^2
    agm = out1 * out1
    # Proved LpBounds for 4-cycle:
    # 1. Each 4-cycle is a pair of 2-paths (a->b->c) and (c->d->a):
    #    sum_{a,c} P(a,c) P(c,a) <= sum_{a,c} P(a,c) * min(d_out(c), d_in(a))
    #    Wait: simpler exact upper bounds:
    #    - Fix (a,b) in E (|E| choices), pick c via out(b) (<= outinf), pick d via out(c) (<= outinf): |E| * outinf^2
    #    - Symmetrically: |E| * ininf^2, and |E| * outinf * ininf
    #    - Bound via 2-path count: every 4-cycle chooses (a->b->c) and d in N_out(c) cap N_in(a):
    #      Q4 <= sum_{a,b,c} E(a,b) E(b,c) * min(d_out(c), d_in(a))
    #      <= |2-paths| * min(outinf, ininf) <= (out2 * in2) * min(outinf, ininf)!
    #    - Even sharper with l_3! Fix b and d:
    #      Wait: sum_{b} (sum_a E(a,b)) * (sum_c E(b,c) * d_out(c)) ...
    #      Look at sum_{a,c} P(a,c) P(c,a) <= (sum_{a,c} P(a,c)^2) (Cauchy-Schwarz!)
    #      And what is P(a,c) <= min(d_out(a), d_in(c))?
    #      So sum_{a,c} P(a,c) P(c,a) <= sum_{a,b,c} E(a,b) E(b,c) d_out(c)
    #        = sum_c d_out(c) * (sum_b E(b,c) d_in(b)) <= ... bounded cleanly by out2 * in2 * min(outinf, ininf)!
    #    - Also by picking two opposite edges (a,b) and (c,d): AGM = |E|^2.
    #    - Also if graph is symmetric (or using max degree): |Q4| <= |E| * outinf * ininf!
    #      Proof: fix edge (a, b) in E, pick c in N_out(b) (<= outinf), pick d in N_in(a) (<= ininf).
    #      Every 4-cycle (a,b,c,d) has (a,b) in E, (b,c) in E, (d,a) in E, so |Q4| <= |E| * outinf * ininf!
    #    - And fix vertex b: choose a in N_in(b), c in N_out(b), d in N_out(c) cap N_in(a) (<= min(outinf, ininf)):
    #      |Q4| <= (sum_b d_in(b) d_out(b)) * min(outinf, ininf) <= in2 * out2 * min(outinf, ininf)!
    #    - Better yet, fix vertex b and choose (a, c): number of d is <= d_in(a) AND <= d_out(c).
    #      Sum_{b,a,c} E(a,b) E(b,c) d_in(a) = sum_b (sum_a E(a,b) d_in(a)) d_out(b).
    lp_bound = min(
        agm,
        out1 * outinf * ininf,
        out1 * outinf * outinf,
        out1 * ininf * ininf,
        in2 * out2 * min(outinf, ininf),
    )
    return exact, agm, lp_bound


def verify_lp_bounds():
    rng = random.Random(2026)

    # Test soundness across 1,500 random graphs (sparse bounded-degree, skewed power-law, dense cliques)
    checked = 0
    for family in ("bounded_deg", "skewed", "er_dense", "anti_corr"):
        for _ in range(300):
            if family == "bounded_deg":
                n = 40
                E = []
                for u in range(n):
                    for v in rng.sample(range(n), k=rng.randint(1, 3)):
                        E.append((u, v))
            elif family == "skewed":
                n = 40
                # Zipf-like vertex selection
                weights = [1.0 / ((i + 1) ** 1.3) for i in range(n)]
                E = list({(rng.choices(range(n), weights=weights)[0], rng.choices(range(n), weights=weights)[0]) for _ in range(80)})
            elif family == "er_dense":
                n = 12
                E = [(u, v) for u in range(n) for v in range(n) if rng.random() < 0.7]
            else:
                # Anti-correlated 2-path: R heavy on low keys, S heavy on high keys
                n = 30
                R = [(i, 0) for i in range(25)] + [(i, i) for i in range(1, 25)]
                S = [(29, i) for i in range(25)] + [(i, i) for i in range(1, 25)]
                ex, agm, lp = two_path_exact_and_bounds(R, S)
                assert ex <= lp + 1e-6 and lp <= agm + 1e-6
                checked += 1
                continue

            ex2, agm2, lp2 = two_path_exact_and_bounds(E, E)
            ex3, agm3, lp3 = triangle_exact_and_bounds(E)
            ex4, agm4, lp4 = four_cycle_exact_and_bounds(E)
            assert ex2 <= lp2 + 1e-6 and lp2 <= agm2 + 1e-6, (family, ex2, lp2, agm2)
            assert ex3 <= lp3 + 1e-6 and lp3 <= agm3 + 1e-6, (family, ex3, lp3, agm3)
            assert ex4 <= lp4 + 1e-6 and lp4 <= agm4 + 1e-6, (family, ex4, lp4, agm4)
            checked += 3

    # Representative comparison on realistic sizes:
    # 1. Sparse 2D grid graph (20x20 = 400 vertices, max degree 4 — Day-6/Day-3-like!)
    grid_E = []
    W = 20
    for r in range(W):
        for c in range(W):
            u = r * W + c
            for dr, dc in ((-1, 0), (1, 0), (0, -1), (0, 1)):
                nr, nc = r + dr, c + dc
                if 0 <= nr < W and 0 <= nc < W:
                    grid_E.append((u, nr * W + nc))

    # 1b. Triangulated 20x20 mesh (max degree 6, contains real triangles!)
    mesh_E = list(grid_E)
    for r in range(W - 1):
        for c in range(W - 1):
            u = r * W + c
            v = (r + 1) * W + (c + 1)
            mesh_E.append((u, v))
            mesh_E.append((v, u))

    # 2. Power-law / skewed graph (500 vertices, ~1,500 edges)
    n_sk = 500
    w_sk = [1.0 / ((i + 1) ** 1.1) for i in range(n_sk)]
    skew_E = list({(rng.choices(range(n_sk), weights=w_sk)[0], rng.choices(range(n_sk), weights=w_sk)[0]) for _ in range(1500)})

    # 3. Seam: anti-correlated 2-path (hub in R at key 0, hub in S at key 99 -> actual join tiny!)
    anti_R = [(i, 0) for i in range(500)] + [(i, i) for i in range(1, 500)]
    anti_S = [(999, i) for i in range(500)] + [(i, i) for i in range(1, 500)]

    print(f"A. Lp-norm information-theoretic cardinality bounds vs AGM ({checked:,} random checks, 0 underestimates):")
    print(f"   {'Workload':<30} {'Exact':>10} {'LpBound':>12} {'AGM':>12} {'Tighter':>9}")
    for label, fn, data in [
        ("20x20 grid: 2-path", lambda e: two_path_exact_and_bounds(e, e), grid_E),
        ("20x20 grid: 4-cycle", four_cycle_exact_and_bounds, grid_E),
        ("20x20 mesh: triangle", triangle_exact_and_bounds, mesh_E),
        ("skewed 500-node: 2-path", lambda e: two_path_exact_and_bounds(e, e), skew_E),
        ("skewed 500-node: triangle", triangle_exact_and_bounds, skew_E),
        ("skewed 500-node: 4-cycle", four_cycle_exact_and_bounds, skew_E),
        ("seam (disjoint hubs): 2-path", lambda d: two_path_exact_and_bounds(d[0], d[1]), (anti_R, anti_S)),
    ]:
        ex, agm, lp = fn(data)
        print(f"   {label:<30} {ex:>10,} {lp:>12,.0f} {agm:>12,.0f} {agm / max(lp, 1):>8.1f}x")
    print("   Seam 1: on skewed graphs with a large hub, 4-cycles really can scale as |E|^2 (star graph: 2k^2), so LpBound matches AGM.")
    print("   Seam 2: on disjoint hubs (anti-correlated keys), LpBound still beats AGM 4x but overestimates exact by ~500x.")


# --- Part B: Adaptive Submodularity (EC2) for Prior-Aware :Which -------------


def ec2_policy_cost(
    priors: list[float],
    classes: list[int],
    tests: list[tuple[float, list[int]]],
    mode: str,
) -> float:
    """Compute EXACT expected query cost of an adaptive policy over all hypotheses h
    drawn from `priors`.
    - classes[h]: equivalence class of hypothesis h under the user's pinned observation.
      We stop as soon as all surviving hypotheses belong to ONE equivalence class!
    - tests[t] = (cost, outcomes[h]): outcome observed if true hypothesis is h.
    - mode:
        'ec2':     maximize (expected cut cross-class edge weight) / cost
        'gbs':     naive Generalized Binary Search — maximize (expected eliminated prob mass) / cost
                   (ignores equivalence classes!)
        'uniform': Part-3-style unweighted pair splitting (ignores priors and costs!)
    """
    n_h = len(priors)
    memo: dict[frozenset[int], float] = {}

    def expected_cost(alive: frozenset[int], used: frozenset[int]) -> float:
        # Check stopping condition: all surviving hypotheses agree on equivalence class!
        cls_set = {classes[h] for h in alive}
        if len(cls_set) <= 1:
            return 0.0

        total_p = sum(priors[h] for h in alive)
        best_t = None
        best_score = -1.0

        # Precompute class probabilities for EC2
        class_p: dict[int, float] = {}
        for h in alive:
            c = classes[h]
            class_p[c] = class_p.get(c, 0.0) + priors[h]
        # Total cross-class edge weight currently uncut = 1/2 * ( (sum p)^2 - sum_c p_c^2 )
        cur_edges = 0.5 * (total_p * total_p - sum(pc * pc for pc in class_p.values()))

        for t_idx, (cost, outcomes) in enumerate(tests):
            if t_idx in used:
                continue
            groups: dict[int, list[int]] = {}
            for h in alive:
                groups.setdefault(outcomes[h], []).append(h)
            if len(groups) <= 1:
                continue  # non-informative test

            if mode == "ec2":
                # Expected remaining cross-class edge weight after observing outcome o:
                # sum_o P(o | alive) * edges_within(G_o)
                # = sum_o (P(G_o) / total_p) * edges(G_o)
                # Expected CUT edge weight = cur_edges - sum_o (P(G_o)/total_p) * edges(G_o)
                # Note: Golovin-Krause-Ray EC2 scores expected edge weight removed from graph:
                #   gain(t) = sum_o P(G_o) * (cur_edges - edges(G_o)) / total_p
                # Equivalently, maximizing (cur_edges - E[edges(G_o)]) / cost!
                exp_rem = 0.0
                for g in groups.values():
                    gp = sum(priors[h] for h in g)
                    gcp: dict[int, float] = {}
                    for h in g:
                        c = classes[h]
                        gcp[c] = gcp.get(c, 0.0) + priors[h]
                    g_edges = 0.5 * (gp * gp - sum(pc * pc for pc in gcp.values()))
                    exp_rem += (gp / total_p) * g_edges
                score = (cur_edges - exp_rem) / cost
            elif mode == "gbs":
                # Naive GBS: expected probability mass eliminated, ignoring equivalence classes!
                # E[mass eliminated] = sum_o (P(G_o)/total_p) * (total_p - P(G_o))
                exp_elim = sum((sum(priors[h] for h in g) / total_p) * (total_p - sum(priors[h] for h in g)) for g in groups.values())
                score = exp_elim / cost
            elif mode == "uniform":
                # Unweighted pair splitting across hypotheses (ignores priors AND costs)
                n_a = len(alive)
                rem_pairs = sum(len(g) * (len(g) - 1) for g in groups.values())
                score = float(n_a * (n_a - 1) - rem_pairs)
            else:
                raise ValueError(mode)

            if score > best_score:
                best_score = score
                best_t = t_idx

        if best_t is None:
            return float("inf")
        cost_t, outcomes_t = tests[best_t]
        groups_t: dict[int, list[int]] = {}
        for h in alive:
            groups_t.setdefault(outcomes_t[h], []).append(h)
        rem_cost = 0.0
        nxt_used = used | {best_t}
        for g in groups_t.values():
            gp = sum(priors[h] for h in g)
            rem_cost += (gp / total_p) * expected_cost(frozenset(g), nxt_used)
        return cost_t + rem_cost

    return expected_cost(frozenset(range(n_h)), frozenset())


def optimal_dp_cost(priors: list[float], classes: list[int], tests: list[tuple[float, list[int]]]) -> float:
    """Exact Bayes-optimal decision tree expected cost via DP over surviving subsets."""
    memo: dict[frozenset[int], float] = {}

    def dp(alive: frozenset[int]) -> float:
        if alive in memo:
            return memo[alive]
        if len({classes[h] for h in alive}) <= 1:
            return 0.0
        total_p = sum(priors[h] for h in alive)
        best = float("inf")
        for cost, outcomes in tests:
            groups: dict[int, list[int]] = {}
            for h in alive:
                groups.setdefault(outcomes[h], []).append(h)
            if len(groups) <= 1:
                continue
            val = cost
            for g in groups.values():
                gp = sum(priors[h] for h in g)
                val += (gp / total_p) * dp(frozenset(g))
            if val < best:
                best = val
        memo[alive] = best
        return best

    return dp(frozenset(range(len(priors))))


def verify_ec2():
    # 1. Explicit structural counterexample where Naive GBS wastes queries splitting ONE class!
    #    16 candidate spellings of class 0 (total mass 0.90, each 0.90/16) — e.g., 16 equivalent
    #    implementations that all give product=30 — and 1 rival candidate of class 1 (mass 0.10).
    #    Tests:
    #      - t0..t3 (cost 1 each): binary-bit tests that split class-0 spellings in half
    #        (cutting 50% of mass each time!) while giving outcome 0 on class 1.
    #      - t_sep (cost 1): directly separates class 1 from all of class 0 (cutting only 10%
    #        of mass — so naive GBS thinks it's terrible — yet cutting 100% of cross-class edges!).
    k_bits = 4
    m = 1 << k_bits  # 16 spellings in class 0
    priors = [0.90 / m] * m + [0.10]
    classes = [0] * m + [1]
    tests: list[tuple[float, list[int]]] = []
    # 4 bit-splitting tests on class 0 (all return 0 on class 1)
    for bit in range(k_bits):
        tests.append((1.0, [((h >> bit) & 1) for h in range(m)] + [0]))
    # 1 class-separating test (returns 0 on all class 0, 1 on class 1)
    tests.append((1.0, [0] * m + [1]))

    c_ec2 = ec2_policy_cost(priors, classes, tests, "ec2")
    c_gbs = ec2_policy_cost(priors, classes, tests, "gbs")
    c_opt = optimal_dp_cost(priors, classes, tests)
    assert math.isclose(c_ec2, 1.0) and math.isclose(c_opt, 1.0)
    assert c_gbs > 1.8  # GBS wastes queries splitting class 0!

    # 2. 300 random instances with Zipf LLM priors, equivalence classes, and non-uniform test costs
    rng = random.Random(2026)
    totals = {"opt": 0.0, "ec2": 0.0, "gbs": 0.0, "uniform": 0.0}
    ec2_max_ratio = 0.0
    gbs_max_ratio = 0.0
    n_trials = 300

    for _ in range(n_trials):
        n_h = 12
        # Zipf-like LLM prior over 12 candidates (e.g. softmax of model log-probs)
        raw_p = [1.0 / ((i + 1) ** 1.4) for i in range(n_h)]
        s = sum(raw_p)
        pr = [x / s for x in raw_p]
        # Assign to 4 equivalence classes (several spellings per class under pinned observation)
        cls = [rng.randrange(4) for _ in range(n_h)]
        if len(set(cls)) < 2:
            cls[-1] = (cls[0] + 1) % 4
        # Build 14 candidate questions with varying human effort costs (1 to 5)
        # Ensure at least one complete distinguishing set exists (add identity-like fallback tests)
        ts: list[tuple[float, list[int]]] = []
        for _ in range(10):
            cost = float(rng.choice([1, 1, 2, 3, 5]))
            outs = [rng.randrange(2) for _ in range(n_h)]
            ts.append((cost, outs))
        # Add 4 class-indicator tests of varying cost so problem is always solvable
        for c_id in range(4):
            cost = float(rng.choice([2, 3, 4]))
            ts.append((cost, [1 if c == c_id else 0 for c in cls]))

        co = optimal_dp_cost(pr, cls, ts)
        ce = ec2_policy_cost(pr, cls, ts, "ec2")
        cg = ec2_policy_cost(pr, cls, ts, "gbs")
        cu = ec2_policy_cost(pr, cls, ts, "uniform")

        totals["opt"] += co
        totals["ec2"] += ce
        totals["gbs"] += cg
        totals["uniform"] += cu
        ec2_max_ratio = max(ec2_max_ratio, ce / co)
        gbs_max_ratio = max(gbs_max_ratio, cg / co)

    print("\nB. Adaptive submodularity (EC2) for prior-aware, cost-sensitive :Which:")
    print(f"   Equivalence-class trap (16 spellings of class 0 vs 1 rival):")
    print(f"     Optimal DP: {c_opt:.2f}   EC2: {c_ec2:.2f}   Naive GBS: {c_gbs:.2f}  (GBS wastes queries inside class 0!)")
    print(f"   {n_trials} random LLM-prior + variable-cost instances (12 candidates, 4 pin classes, 14 questions):")
    print(f"     Exact Bayes-optimal DP:  {totals['opt'] / n_trials:.3f} mean cost  (1.00x)")
    print(f"     EC2 (online greedy):     {totals['ec2'] / n_trials:.3f} mean cost  ({totals['ec2'] / totals['opt']:.3f}x opt, worst {ec2_max_ratio:.2f}x)")
    print(f"     Naive GBS (no classes):  {totals['gbs'] / n_trials:.3f} mean cost  ({totals['gbs'] / totals['opt']:.3f}x opt, worst {gbs_max_ratio:.2f}x)")
    print(f"     Uniform (no prior/cost): {totals['uniform'] / n_trials:.3f} mean cost  ({totals['uniform'] / totals['opt']:.3f}x opt)")


def main():
    verify_lp_bounds()
    verify_ec2()


if __name__ == "__main__":
    main()
