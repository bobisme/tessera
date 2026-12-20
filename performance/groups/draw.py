"""Four expanded families; include two signed terms at total degree four."""

import sys
from collections import Counter

state = int(sys.argv[1])


def pick(n):
    global state
    state = (6364136223846793005 * state + 1) % (1 << 64)
    return (state >> 32) % n


for middle in [-2, 3, 1, 5]:
    for _ in range(6):
        terms = Counter()
        for degree in range(1, 5):
            i = pick(degree // 2 + 1)
            sign = 1 if degree == 4 or pick(2) else -1
            residual = [(i, sign)]
            if degree == 4:
                residual.append(((i + 1 + pick(2)) % 3, 1))
            for a, c in residual:
                for k, w in enumerate([1, middle, 1]):
                    terms[tuple(sorted((a + k, degree - a + 2 - k)))] += c * w
        parts = []
        for (a, b), c in sorted(terms.items()):
            monomial = "*".join(["x[i]"] * a + ["x[j]"] * b)
            parts.extend([("+" if c > 0 else "-") + monomial] * abs(c))
        parts.sort(key=lambda s: s.startswith("-"))
        print("f(x) ← ∑i,j " + "".join(parts).lstrip("+"))
