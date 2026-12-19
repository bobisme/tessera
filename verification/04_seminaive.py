#!/usr/bin/env -S uv run --python 3.12
# /// script
# requires-python = ">=3.12"
# ///
"""The frontier optimization is the derivative of the fixed-point step (day 5).

Claims under test (notes/brainstorm.md, "One derivative"):

1. For F(S) = S ∪ step(S), when `step` distributes over union (it is linear),
   the change to F caused by a change Δ is step(Δ) minus what is already known.
   Iterating that change reaches the same least fixed point as iterating F,
   and applies `step` to each element exactly once.
2. The rule depends on the algebra. For a bilinear step (pairs drawn from S)
   the linear rule is wrong; the bilinear rule Δ ⊗ S is right.

Run:  uv run --python 3.12 verification/04_seminaive.py
The puzzle answer is compared with the reference but never printed.
"""

from __future__ import annotations

import os
import random
import subprocess
import sys
import time
from pathlib import Path

AOC = Path(os.environ.get("AOC_DIR", Path(__file__).resolve().parent / "../../aoc/2026")).resolve()

EXAMPLE = "[9] [*9] [/2] [1->9] [oct] [bksp]"


def press(btn: str, val: int) -> int:
    """One button on one display. Presses that overflow four digits are rejected."""
    if btn == "oct":
        nxt = int(oct(val)[2:])
    elif btn == "bksp":
        nxt = int(str(val)[:-1] or 0)
    elif btn.startswith("*"):
        nxt = val * int(btn[1:])
    elif btn.startswith("/"):
        nxt = val // int(btn[1:])
    elif "->" in btn:
        nxt = int(str(val).replace(btn[0], btn[-1]))
    else:
        nxt = int(str(val) + btn)
    return val if nxt >= 10_000 else nxt


def step(buttons, displays):
    """Linear in `displays`: the image of a union is the union of the images."""
    return {press(b, v) for v in displays for b in buttons}


def naive(buttons, start):
    known, presses, rounds = set(start), 0, 0
    while True:
        presses += len(known) * len(buttons)
        nxt = known | step(buttons, known)
        rounds += 1
        if nxt == known:
            return known, presses, rounds
        known = nxt


def seminaive(buttons, start):
    known, delta, presses, rounds = set(start), set(start), 0, 0
    while delta:
        presses += len(delta) * len(buttons)
        delta = step(buttons, delta) - known  # the derivative of F at `known`
        known |= delta
        rounds += 1
    return known, presses, rounds


def pair_sums(a, b, limit):
    return {x + y for x in a for y in b if x + y <= limit}


def bilinear_demo():
    """Closure of a set under pairwise addition, up to a limit."""
    gens, limit = {6, 10, 15}, 400

    known, work_naive = set(gens), 0
    while True:
        work_naive += len(known) ** 2
        nxt = known | pair_sums(known, known, limit)
        if nxt == known:
            break
        known = nxt
    truth = known

    known, delta = set(gens), set(gens)  # wrong: treats the step as linear
    while delta:
        delta = pair_sums(delta, delta, limit) - known
        known |= delta
    wrong = known

    known, delta, work_right = set(gens), set(gens), 0  # right: Δ ⊗ S, with Δ ⊆ S
    while delta:
        work_right += len(delta) * len(known)
        delta = pair_sums(delta, known, limit) - known
        known |= delta
    right = known

    print(f"  closure of {sorted(gens)} under + up to {limit}: {len(truth)} elements")
    print(f"  linear rule  step(Δ, Δ):  {len(wrong)} elements  -> {'correct' if wrong == truth else 'WRONG, misses ' + str(len(truth - wrong))}")
    print(f"  bilinear rule step(Δ, S): {len(right)} elements  -> {'correct' if right == truth else 'WRONG'}")
    print(f"  pair additions: naive {work_naive:,}, bilinear semi-naive {work_right:,} ({work_naive / work_right:.1f}x fewer)")
    assert right == truth and wrong != truth


def main():
    buttons = EXAMPLE.strip("[]").split("] [")

    # The law the derivation rests on: step is a union homomorphism.
    rng = random.Random(5)
    for _ in range(2000):
        a = {rng.randrange(10_000) for _ in range(rng.randrange(30))}
        b = {rng.randrange(10_000) for _ in range(rng.randrange(30))}
        assert step(buttons, a | b) == step(buttons, a) | step(buttons, b)
    print("step(A ∪ B) == step(A) ∪ step(B) on 2,000 random pairs of sets")

    for name, text in (("example", EXAMPLE), ("real input", None)):
        if text is None:
            path = AOC / "2026-05.input"
            if not path.exists():
                continue
            text = path.read_text().strip()
        btns = text.strip("[]").split("] [")
        t0 = time.perf_counter()
        a, pa, _ = naive(btns, {0})
        t1 = time.perf_counter()
        b, pb, rb = seminaive(btns, {0})
        t2 = time.perf_counter()
        assert a == b
        print(f"{name}: {len(btns)} buttons, {len(a):,} reachable displays, {rb} rounds")
        print(f"  button presses: naive {pa:,}  semi-naive {pb:,}  ({pa / pb:.1f}x fewer)")
        print(f"  time: naive {1e3 * (t1 - t0):.1f} ms  semi-naive {1e3 * (t2 - t1):.1f} ms")
        if name == "example":
            assert sum(a) == 35332647  # the published example
        else:
            out = subprocess.run([sys.executable, "-B", "2026-05.py"], cwd=AOC, capture_output=True, text=True, check=True).stdout
            ref = {int(f[2]): f[3] for f in (line.split("\t") for line in out.splitlines()) if len(f) >= 5}
            print(f"  matches reference part 2: {ref.get(2) == str(sum(a))}")

    print("bilinear step (the linear rule must not be used):")
    bilinear_demo()


if __name__ == "__main__":
    main()
