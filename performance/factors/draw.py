"""Generate expanded, mixed-degree scores. No factors in the source syntax."""

import sys
from collections import Counter

state = int(sys.argv[1])


def pick(n):
    global state
    state = (6364136223846793005 * state + 1) % (1 << 64)
    return (state >> 32) % n


for middle in [-2, 3, 1]:
    for _ in range(6):
        terms = Counter()
        for degree in range(1, 5):
            i = pick(degree // 2 + 1)
            sign = 1 if degree == 4 or pick(2) else -1
            for k, c in enumerate([1, middle, 1]):
                a, b = sorted([i + k, degree - i + 2 - k])
                terms[a, b] += sign * c
        parts = []
        for (a, b), c in sorted(terms.items(), reverse=True):
            monomial = "*".join(["x[i]"] * a + ["x[j]"] * b)
            parts.extend([("+" if c > 0 else "-") + monomial] * abs(c))
        parts.sort(key=lambda s: s.startswith("-"))
        print("f(x) ← ∑i,j " + "".join(parts).lstrip("+"))
