# /// script
# requires-python = ">=3.12"
# dependencies = ["z3-solver", "python-sat==1.9.dev27"]
# ///
"""Which observations distinguish the behaviours in experiment 01's finite bank?

Run: uv run --python 3.12 verification/11_questions.py [--play array|scalar]
We know the result type and count each distinct row once. Nothing here treats
agreement on the bank as equivalence of programs on arbitrary inputs.
"""

import argparse
import random
import runpy
from bisect import bisect_left, bisect_right
from collections import Counter, defaultdict
from itertools import chain
from pathlib import Path
from statistics import mean
from typing import NamedTuple

from pysat.card import CardEnc
from pysat.solvers import Solver

miner = runpy.run_path(str(Path(__file__).with_name("01_laws_from_enumeration.py")))
bank = miner["banks"]()[0]
ERR = miner["ERR"]
# An optimal suite found by minimum_suite. Keep the game reproducible even if
# a different SAT solver returns a different optimum. Checked in main().
SUITE = (0, 1, 3, 7, 18, 20, 28, 53, 81, 86, 88, 99, 110, 125, 130)


class Question(NamedTuple):
    column: int
    threshold: int
    no: tuple
    yes: tuple


def partition(rows, col):
    groups = defaultdict(list)
    for row in rows:
        groups[row[col]].append(row)
    return list(groups.values())


def best_input(groups):
    """Minimize pairs still indistinguishable, breaking ties in bank order."""

    def score(i):
        return sum(n * (n - 1) for g in groups for n in Counter(r[i] for r in g).values())

    return min(range(len(bank)), key=score)


def greedy_suite(groups):
    chosen = []
    while groups:
        i = best_input(groups)
        chosen.append(i)
        groups = [h for g in groups for h in partition(g, i) if len(h) > 1]
    return chosen


def conflicts(groups, chosen):
    """For each collision, return a necessary clause: select a differing input."""
    for rows in groups:
        seen = {}
        for row in rows:
            key = tuple(row[i] for i in chosen)
            other = seen.setdefault(key, row)
            if row is not other:
                yield tuple(i + 1 for i, (x, y) in enumerate(zip(row, other)) if x != y)


def minimum_suite(groups, greedy):
    # Removing a greedy column exposes hard pairs. Add further pairs lazily.
    clauses = {c for i in greedy for c in conflicts(groups, sorted(set(greedy) - {i}))}
    columns = range(1, len(bank) + 1)
    for k in range(1, len(greedy) + 1):
        bound = CardEnc.atmost(lits=list(columns), bound=k)
        with Solver(name="cadical195", bootstrap_with=bound.clauses) as solver:
            solver.append_formula(sorted(clauses))
            while solver.solve():
                model = set(solver.get_model())
                chosen = [i - 1 for i in columns if i in model]
                new = set(conflicts(groups, chosen))
                if not new:
                    assert len(chosen) == k
                    return chosen
                assert () not in new and clauses.isdisjoint(new)
                solver.append_formula(sorted(new))
                clauses.update(new)
    raise AssertionError("greedy suite should be feasible")


def preview(v, width):
    if isinstance(v, tuple):
        return len(v), v[:width], v[-width:] if width else ()
    return v


def adaptive(rows, depth=0):
    if len(rows) == 1:
        yield depth
        return
    for group in partition(rows, best_input([rows])):
        yield from adaptive(group, depth + 1)


def readings(row, kind):
    """Each test asks 'does this reading exist and have value >= threshold?'"""
    for v in row:
        if kind == "S":
            yield v if v != ERR else -float("inf")
        else:
            yield len(v) if v != ERR else -float("inf")
            for j in (0, -1, 1, -2):
                yield v[j] if v != ERR and -len(v) <= j < len(v) else -float("inf")


def splits(rows):
    """Try the most balanced thresholds first, in bank order within ties."""
    n = len(rows)
    later = []
    for col, values in enumerate(zip(*rows)):
        ordered = sorted(values)
        median = ordered[n // 2]
        for i in (bisect_left(ordered, median), bisect_right(ordered, median)):
            if max(i, n - i) == (n + 1) // 2:
                yield col, ordered[i]
            elif 0 < i < n:
                later.append((max(i, n - i), col, ordered[i]))
    for _, col, threshold in sorted(later):
        yield col, threshold


def lower_bound(n):
    """Minimum total depth of n equally likely leaves in any binary tree."""
    height = (n - 1).bit_length()
    return n * (height + 1) - (1 << height)


def binary(rows):
    """Seek a tree attaining the unrestricted lower bound. May fail in general."""
    n = len(rows)
    if n == 1:
        return rows[0]
    seen = set()
    for col, threshold in splits(rows):
        yes = tuple(r for r in rows if r[col] >= threshold)
        if n + lower_bound(len(yes)) + lower_bound(n - len(yes)) > lower_bound(n):
            continue
        if yes in seen:
            continue
        seen.add(yes)
        left = binary([r for r in rows if r[col] < threshold])
        if left is not None:
            right = binary(yes)
            if right is not None:
                return Question(col, threshold, left, right)
    return None


def replay(tree, row):
    depth = 0
    while isinstance(tree, Question):
        col, threshold, left, right = tree
        tree = right if row[col] >= threshold else left
        depth += 1
    assert tree is row
    return depth


def question(kind, col, threshold):
    fields = ["length", "first", "last", "second", "second-last"] if kind == "A" else ["result"]
    i, field = divmod(col, len(fields))
    return f"{list(bank[SUITE[i]])} → {fields[field]} ≥ {threshold}?"


def play(kind):
    # Skip the full bank and SAT search when playing.
    table = miner["enumerate_chains"]("A", tuple(bank[i] for i in SUITE), 4)
    programs = {tuple(readings(row, t)): p for (t, row), p in miner["canonical"](table).items() if t == kind}
    tree = binary(list(programs))
    assert tree is not None
    print("Think of a pipeline from experiment 01, up to four steps.")
    print("Answer n for a missing cell or an error. Enter q to stop.")
    while isinstance(tree, Question):
        col, threshold, left, right = tree
        reply = input(question(kind, col, threshold) + " [y/n/q] ").strip().lower()
        if reply == "q":
            return
        if reply in ("y", "n"):
            tree = right if reply == "y" else left
    representative = programs[tree]
    size = sum(key == table[representative] for key in table.values())
    print(f"One match: {miner['show'](representative)}. {size} spellings in this bank class.")
    print("Outside the candidate set the answers can lead to a false match.")


def report(label, depths, total):
    depths = list(depths)
    assert len(depths) == total
    print(f"{label}: mean {mean(depths):.3f}, max {max(depths)}, histogram {dict(sorted(Counter(depths).items()))}")


def fresh_inputs(table, reps):
    """Look for non-representatives that disagree with their representative."""
    rng = random.Random(99)
    split = set()
    for _ in range(150):
        xs = tuple(rng.randint(-9, 12) for _ in range(rng.randrange(15)))
        results = {(): xs}
        for program, key in table.items():  # prefixes and representatives precede their uses
            if program:
                x = results[program[:-1]]
                results[program] = ERR if x == ERR else miner["OPS"][program[-1]].fn(x)
                if results[program] != results[reps[key]]:
                    if not split:
                        print("first split:", xs, miner["show"](program), "vs", miner["show"](reps[key]))
                    split.add(program)
    classes = {table[p] for p in split}
    print(f"150 fresh inputs: {len(split)} pipelines split from their representatives in {len(classes)} classes")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--play", choices=("array", "scalar"))
    args = parser.parse_args()
    if args.play:
        return play("A" if args.play == "array" else "S")
    table = miner["enumerate_chains"]("A", bank, 4)
    reps = miner["canonical"](table)
    typed = {t: [row for kind, row in reps if kind == t] for t in ("A", "S")}
    groups = list(typed.values())
    print(
        f"{len(table):,} typed pipelines, {len(reps):,} rows on {len(bank)} inputs:",
        {t: len(g) for t, g in typed.items()},
    )
    greedy = greedy_suite(groups)
    suite = minimum_suite(groups, greedy)
    assert next(conflicts(groups, suite), None) is None
    assert len(SUITE) == len(suite) and next(conflicts(groups, SUITE), None) is None
    print(f"fixed full-output suites: greedy {len(greedy)}, SAT minimum {len(suite)}; bank indices {suite}")
    for width in (0, 1, 2):
        count = len({(kind, tuple(preview(v, width) for v in row)) for kind, row in reps})
        print(f"length and {width} cells at each end (scalars unchanged): {count:,} rows")
    report("adaptive full output", chain.from_iterable(adaptive(g) for g in groups), len(reps))
    for t, g in typed.items():
        rows = [tuple(readings((r[i] for i in SUITE), t)) for r in g]
        assert len(set(rows)) == len(rows)
        tree = binary(rows)
        assert tree is not None
        depths = [replay(tree, row) for row in rows]
        report(f"{t} yes/no", depths, len(rows))
        assert sum(depths) == lower_bound(len(rows))
        assert max(depths) == (len(rows) - 1).bit_length()
        print(
            "total depth = binary lower bound:",
            sum(depths),
            "first question:",
            question(t, tree.column, tree.threshold),
        )
    fresh_inputs(table, reps)


if __name__ == "__main__":
    main()
