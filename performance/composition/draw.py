"""Balanced crossover: each book supplies components for eight new sums."""

import sys
from pathlib import Path

state = int(sys.argv[1])
root = Path(__file__).resolve().parent.parent


def pick(n):
    global state
    state = (6364136223846793005 * state + 1) % (1 << 64)
    return (state >> 32) % n


for source in ["laws/training.txt", "composition/training-b.txt"]:
    terms = [s.split("∑i,j ")[1] for s in (root / source).read_text().splitlines()]
    pairs = [(i, j) for i in range(6) for j in range(i)]
    for _ in range(8):
        i, j = pairs.pop(pick(len(pairs)))
        op = ["+", "-"][pick(2)]
        first = f"({terms[i]})"
        second = f"({terms[j]})"
        if source.startswith("laws"):
            first += "*x[i]*x[j]"
            if pick(2):
                second += "*x[i]²*x[j]²"
        print(f"f(x) ← ∑i,j {first}{op}{second}")

for line in (root / "structure/first.txt").read_text().splitlines()[10:]:
    print(line)
