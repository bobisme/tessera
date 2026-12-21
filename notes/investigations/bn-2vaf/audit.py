"""Audit a scored run: python audit.py OUT_DIR

Observations and rejections per arm at budget 64, and whether each wrong
accepted formula agrees with its source on every array the short3 arm can
ask about (two or three integers from -3 to 3)."""

import csv
import itertools
import re
import statistics
import sys
from collections import defaultdict

out = sys.argv[1]
rows = list(csv.DictReader(open(f"{out}/results.tsv"), delimiter="\t"))
cases = {i + 1: line.rstrip("\n").split("\t") for i, line in enumerate(open(f"{out}/cases.tsv"))}


def parse(text):
    """Pair body over x[i], x[j] with + - * and parentheses, as a function."""
    tokens = re.findall(r"x\[[ij]\]|[()+\-*]", text)
    pos = 0

    def peek():
        return tokens[pos] if pos < len(tokens) else None

    def take():
        nonlocal pos
        pos += 1
        return tokens[pos - 1]

    def atom():
        t = take()
        if t == "(":
            e = expr()
            assert take() == ")"
            return e
        k = 0 if t == "x[i]" else 1
        return lambda v: v[k]

    def term():
        e = atom()
        while peek() == "*":
            take()
            a, b = e, atom()
            e = lambda v, a=a, b=b: a(v) * b(v)
        return e

    def expr():
        e = term()
        while peek() in ("+", "-"):
            op = take()
            a, b = e, term()
            e = (lambda v, a=a, b=b: a(v) + b(v)) if op == "+" else (lambda v, a=a, b=b: a(v) - b(v))
        return e

    e = expr()
    assert pos == len(tokens)
    return lambda xs: sum(e((a, b)) for a in xs for b in xs)


def law(formula):
    terms = [tuple(map(int, t)) for t in re.findall(r"(-?\d+)·S(\d+)·S(\d+)", formula)]
    s = lambda xs, k: sum(x**k for x in xs)
    return lambda xs: sum(c * s(xs, i) * s(xs, j) for c, i, j in terms)


print("| arm | status | runs | median observations | max | median rejected |")
print("|---|---|---|---|---|---|")
groups = defaultdict(list)
for r in rows:
    if r["budget"] == "64" and r["observations"] != "-":
        groups[r["arm"], r["status"]].append(r)
for (arm, status), g in sorted(groups.items()):
    o = [int(r["observations"]) for r in g]
    j = [int(r["rejected"]) for r in g]
    print(f"| {arm} | {status} | {len(g)} | {statistics.median(o)} | {max(o)} | {statistics.median(j)} |")

arrays = [t for n in (2, 3) for t in itertools.combinations_with_replacement(range(-3, 4), n)]
seen, agree, differ = set(), 0, []
for r in rows:
    key = (r["case"], r["formula"])
    if r["status"] != "WRONG" or key in seen:
        continue
    seen.add(key)
    source = cases[int(r["case"])][1].split("∑i,j", 1)[1]
    f, g = parse(source), law(r["formula"])
    if all(f(xs) == g(xs) for xs in arrays):
        agree += 1
    else:
        differ.append(key)
print(f"\nDistinct wrong formulas: {len(seen)}. Agree with the source on every "
      f"short3 input: {agree}. Differ on some short3 input: {len(differ)}.")
for case, formula in differ:
    print(f"- case {case}: `{formula}`")
