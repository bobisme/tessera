"""Draw held-out pair scores: python draw.py SEED. Prints family<TAB>source.
SEED is decimal, or hexadecimal with a 0x prefix."""

import sys

state = int(sys.argv[1], 0) % (1 << 64)


def pick(n):
    global state
    state = (6364136223846793005 * state + 1) % (1 << 64)
    return (state >> 32) % n


def power(v, n):
    return "*".join([v] * n)


def monomial(i, j):
    return "*".join(["x[i]"] * i + ["x[j]"] * j)


def times(c, text):
    """c copies of text, by doubling. The language has no constants."""
    if c == 1:
        return text
    half = times(c // 2, text)
    return f"({half}+{half}" + (f"+{text})" if c % 2 else ")")


def total(terms):
    """Signed sum of (coefficient, text). The first term must be positive."""
    terms = sorted(terms, key=lambda t: t[0] < 0)
    if terms[0][0] < 0:
        # 0 - a, spelled without a constant.
        text = terms[0][1]
        terms.insert(0, (1, f"({text}-{text})"))
    out = ""
    for c, text in terms:
        out += ("+" if c > 0 else "-") + times(abs(c), text)
    return out[1:]


def tree(degree):
    """A random expression of at most this degree."""
    if degree == 1 or pick(5) == 0:
        return ["x[i]", "x[j]"][pick(2)], 1
    if pick(2):
        left = 1 + pick(degree - 1)
        (a, m), (b, n) = tree(left), tree(degree - left)
        return f"({a})*({b})", m + n
    (a, m), (b, n) = tree(degree), tree(degree)
    return f"({a}{['+', '-'][pick(2)]}{b})", max(m, n)


def trees():
    while True:
        text, degree = tree(10)
        if degree >= 5 and len(text) < 600:
            return text


def powers():
    """Powers of sums, whose expansions have large coefficients."""
    parts = []
    for _ in range(1 + pick(2)):
        n = 4 + pick(5)
        base = ["(x[i]+x[j])", "(x[i]-x[j])", "(x[i]*x[i]+x[j])"][pick(3)]
        if "*" in base:
            n = min(n, 5)
        parts.append(([1, 1, -1][pick(3)], power(base, n)))
    return total(parts)


def dense():
    """Every monomial through degree 10, with coefficients from -2 to 2."""
    terms = [(pick(5) - 2, monomial(i, d - i)) for d in range(1, 11) for i in range(d // 2 + 1)]
    return total([t for t in terms if t[0]])


def scaled():
    """Four monomials with three-digit coefficients."""
    chosen = {}
    while len(chosen) < 4:
        d = 1 + pick(10)
        chosen[(pick(d // 2 + 1), d)] = (100 + pick(900)) * [1, -1][pick(2)]
    return total([(c, monomial(i, d - i)) for (i, d), c in sorted(chosen.items())])


def outside():
    """Degree 11 or 12. No formula in the search space is correct."""
    d = 11 + pick(2)
    low = 1 + pick(6)
    i = pick(d // 2 + 1)
    return total([(1, monomial(i, d - i)), (1 + pick(3), monomial(1, low))])


for name, make in [("trees", trees), ("powers", powers), ("dense", dense),
                   ("scaled", scaled), ("outside", outside)]:
    for _ in range(12):
        print(f"{name}\tf(x) ← ∑i,j {make()}")
