"""Emit the first draw verbatim, including any duplicate or cancelling scores."""

import sys

state = int(sys.argv[1])


def pick(n):
    global state
    state = (6364136223846793005 * state + 1) % (1 << 64)
    return (state >> 32) % n


def poly(d):
    terms = []
    for i in range(1 + d // 2):
        term = "*".join(["x[i]"] * i + ["x[j]"] * (d - i))
        for _ in range(1 + pick(3)):
            terms.append(("+" if not terms or pick(2) else "-") + term)
    return "(" + "".join(terms)[1:] + ")"


for case in range(16):
    degree = 5 + pick(6)
    expr = poly(degree)
    if case >= 10:
        expr += "+" + poly(1 + pick(degree - 1))
    print("f(x) ← ∑i,j " + expr)
