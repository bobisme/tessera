"""Deterministic inputs for the checked reduction and matrix experiments."""
import json
import random
import sys

MAX = 2**63 - 1
MIN = -2**63


def reductions():
    for n in (0, 1, 2, 3, 7, 8, 9, 15, 16, 17, 31, 32, 33, 4093, 65536):
        rng = random.Random(19871 + n)
        yield "small", n, [rng.randrange(-32, 33) for _ in range(n)]
        yield "alternating", n, [MAX, -MAX] * (n // 2) + [0] * (n % 2)
        if n >= 2:
            yield "late", n, [1] * (n - 1) + [MAX]
            yield "early", n, [MIN, -1] + [0] * (n - 2)
        if n >= 3:
            yield "cancel", n, [MAX, 1, -1] + [0] * (n - 3)
            # The two vector partial sums can overflow despite safe prefixes.
            yield "reassociate", n, [MAX, -MAX, MAX] + [0] * (n - 3)
        if n >= 9:
            yield "stride8", n, [MAX, -MAX] + [0] * 6 + [MAX] + [0] * (n - 9)


def matrices():
    for m, k, n in ((0, 3, 2), (2, 0, 3), (3, 2, 0), (1, 3, 1),
                    (3, 7, 5), (7, 16, 9), (17, 17, 17), (31, 33, 35),
                    (64, 64, 64), (129, 63, 17), (17, 63, 129), (128, 128, 128)):
        rng = random.Random(19871 + (m << 32) + (k << 16) + n)
        shape = (m, k, n)
        yield "small", shape, [rng.randrange(-16, 17) for _ in range(m*k + k*n)]
        if not m*k*n:
            continue
        a, b = [0] * (m*k), [0] * (k*n)
        a[-1], b[-1] = MAX, 1
        yield "fallback-safe", shape, a + b
        b[-1] = 2
        yield "last-product", shape, a + b
        # Keep the late product failure while introducing an earlier
        # overflowing prefix in cell (0,0), even for a single output cell.
        a[:2] = [MAX, 1]
        b[0] = b[n] = 1
        yield "competing", shape, a + b
        if m > 1 and n > 1:
            a, b = [0] * (m*k), [0] * (k*n)
            a[0] = a[k+1] = MAX
            b[n-1] = b[n] = 2
            yield "row-vs-column", shape, a + b


def cases():
    for tag, n, x in reductions():
        assert len(x) == n
        yield {"program": "sum", "case": tag, "dims": {"n": n}, "input": x}
    for tag, (m, k, n), x in matrices():
        assert len(x) == m*k + k*n
        yield {"program": "matmul", "case": tag, "dims": {"m": m, "k": k, "n": n}, "input": x}


if __name__ == "__main__":
    for row in cases():
        print(json.dumps(row, separators=(",", ":")), file=sys.stdout)
