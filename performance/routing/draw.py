"""A balanced draw and a second draw with a deliberately uninformative singleton."""

import sys
from collections import Counter

state = int(sys.argv[1])


def pick(n):
    global state
    state = (6364136223846793005 * state + 1) % (1 << 64)
    return (state >> 32) % n


for cancel in (False, True):
    for middle in [-2, 3, 1, 7]:
        for _ in range(4):
            terms = Counter()
            signs = [-1, -1, -1] if cancel else [1 if pick(2) else -1 for _ in range(3)]
            for degree in range(1, 5):
                i = pick(degree // 2 + 1)
                if degree < 4:
                    residual = [(i, signs[degree - 1])]
                else:
                    residual = [(i, 2), ((i + 1 + pick(2)) % 3, 1)]
                for a, c in residual:
                    for k, w in enumerate([1, middle, 1]):
                        terms[tuple(sorted((a + k, degree - a + 2 - k)))] += c * w
            parts = []
            for (a, b), c in sorted(terms.items()):
                monomial = "*".join(["x[i]"] * a + ["x[j]"] * b)
                parts.extend([("+" if c > 0 else "-") + monomial] * abs(c))
            parts.sort(key=lambda s: s.startswith("-"))
            print("f(x) ← ∑i,j " + "".join(parts).lstrip("+"))
