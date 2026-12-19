"""Check the frozen examples independently of Tessera. Run with Python 3.12."""

import ast
import csv
import math
import statistics
from collections import Counter
from pathlib import Path


def rank(xs, descending):
    counts = Counter(xs)
    return sorted(counts, key=counts.get, reverse=descending)


def take(xs, n):
    if len(xs) < n:
        raise ValueError("!short")
    return xs[:n]


def add_prefix(xs):
    prefix = take(xs, 2)
    if len(prefix) != len(xs):
        raise ValueError("!shape")
    return [a + b for a, b in zip(xs, prefix, strict=True)]


def center(xs):
    mean = statistics.mean(xs)
    return [x - mean for x in xs]


references = {
    "counts": lambda xs: list(Counter(xs).items()),
    "popular": lambda xs: rank(xs, True),
    "rare": lambda xs: rank(xs, False),
    "top_pair": lambda xs: take(rank(xs, True), 2),
    "day1": lambda xs: tuple(math.prod(take(rank(xs, d), 3)) for d in (True, False)),
    "prefix": lambda xs: take(xs, 2),
    "product": math.prod,
    "prefix_product": lambda xs: math.prod(take(xs, 2)),
    "sum": sum,
    "length": len,
    "mean": statistics.mean,
    "variance": statistics.pvariance,
    "stats": lambda xs: (statistics.mean(xs), statistics.pvariance(xs)),
    "center": center,
    "squares": lambda xs: [x**2 for x in xs],
    "energy": lambda xs: sum(x**2 for x in xs),
    "double": lambda xs: [2 * x for x in xs],
    "add_prefix": add_prefix,
    "positive": lambda xs: [x for x in xs if x > 0],
    "positive_sum": lambda xs: sum(x for x in xs if x > 0),
    "reverse": lambda xs: xs[::-1],
    "ascending": sorted,
    "smallest_pair": lambda xs: take(sorted(xs), 2),
    "dot_reverse": lambda xs: math.sumprod(xs, reversed(xs)),
}


def check():
    seen = set()
    with Path(__file__).with_name("tasks.tsv").open() as file:
        for row in csv.DictReader(file, delimiter="\t"):
            name = row["task"]
            assert name not in seen and row["mistake"]
            seen.add(name)
            for field, result in [("input", "expected"), ("edge", "edge_expected")]:
                xs = list(map(int, row[field].split()))
                raw = row[result]
                expected = raw if raw.startswith("!") else ast.literal_eval(raw)
                try:
                    actual = references[name](xs)
                except statistics.StatisticsError:
                    actual = "!empty"
                except ValueError as error:
                    actual = str(error)
                assert actual == expected, (name, xs, actual, expected)
    assert seen == references.keys()
    print(f"{len(seen)} tasks, {2 * len(seen)} reference cases passed")


if __name__ == "__main__":
    check()
