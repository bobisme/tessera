"""Write each attempted specification and record what spec and synth answer.

Usage: python run.py PATH_TO_TESSERA > results.txt
"""

import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent

RANK = """pub quantile(input)
  spec
    requires input nonempty
    ensures result ∈ input
    ensures {q} × count(input < result) {less} {p} × length(input)
    ensures {q} × count(input > result) {more} {r} × length(input)
  ← ?
"""

SPECS = {
    # 1. Quantile. "literal" files state synthesis.md as written.
    "quantile-literal": """use std.seq (reverse)

pub quantile(xs, p) : Vec Real × Real → Real
  spec
    requires length(xs) > 0
    requires p ≥ 0.0 ∧ p ≤ 1.0
    ensures quantile(reverse(xs), p) = result
    ensures quantile(xs, 0.0) ≤ result
  ← ?
""",
    # Drops order invariance and interpolation: one call only.
    "quantile-range": """pub quantile(xs, p) : Vec Real × Real → Real
  spec
    requires length(xs) > 0
    requires p ≥ 0.0
    requires p ≤ 1.0
    ensures min(xs) ≤ result
    ensures result ≤ max(xs)
  ← ?
""",
    # Drops interpolation: picks an input value by rank, fixed p.
    **{
        f"quantile-rank-{p}-{q}": RANK.format(p=p, q=q, r=q - p, less="<", more="≤")
        for p, q in [(1, 4), (1, 2), (3, 4), (9, 10), (19, 20)]
    },
    # 2. Mergeable summary.
    "summary-literal": """pub type Summary ← ⟨count: Int ∥ total: Int ∥ low: Int ∥ high: Int⟩

pub merge(a, b) : Summary × Summary → Summary
  spec
    ensures result = merge(b, a)
  ← ?

pub summarize(xs) : Vec Int → Summary
  spec
    requires length(xs) > 1
    ensures result = merge(summarize(take(1, xs)), summarize(drop(1, xs)))
    ensures result.count = length(xs)
    ensures result.total = sum(xs)
  ← ?
""",
    # Only the outputs, with no merge.
    "summary-fields": """pub summarize(input)
  spec
    requires input nonempty
    ensures result.count count-of input
    ensures result.total sum-of input
    ensures result.variance population-variance-of input
  ← ?
""",
    "summary-extremes": """pub summarize(input)
  spec
    requires input nonempty
    ensures result.count count-of input
    ensures result.low min-of input
    ensures result.high max-of input
  ← ?
""",
    # 3. Verdict.
    "verdict-literal": """pub type Verdict ← Faster | Same | Slower

flip(v) : Verdict → Verdict ←
  match v
    Faster → Slower
    Same → Same
    Slower → Faster

pub verdict(before, after, tolerance) : Real × Real × Real → Verdict
  spec
    requires before > 0.0
    requires after > 0.0
    requires tolerance ≥ 0.0
    ensures verdict(after, before, tolerance) = flip(result)
    ensures verdict(before, before, tolerance) = Same
  ← ?
""",
    # Drops every property that needs a second call.
    "verdict-onecall": """pub verdict(before, after) : Int × Int → Int
  spec
    requires before > 0
    requires after > 0
    ensures if before = after then result = 0 else true
    ensures result ≥ -1
    ensures result ≤ 1
  ← ?
""",
    # Same request through a typed helper, the form examples/specs/adequacy.tes uses.
    "verdict-helper": """allowed(result, before, after) : Int × Int × Int → Bool ←
  if before = after then result = 0 else result ≥ -1

pub verdict(before, after) : Int × Int → Int
  spec
    requires before > 0
    ensures allowed(result, before, after)
  ← ?
""",
    # Controls: the easiest typed hole, and minimum and maximum as short lists.
    "control-identity": """pub same(n) : Int → Int
  spec
    ensures result = n
  ← ?
""",
    "summary-end-lists": """pub summarize(input)
  spec
    requires input nonempty
    ensures result.low length = 1
    ensures result.low smallest-of input
    ensures result.high length = 1
    ensures result.high largest-of input
  ← ?
""",
    "summary-mixed": """pub summarize(input)
  spec
    requires input nonempty
    ensures result.low length = 1
    ensures result.low smallest-of input
    ensures result.count count-of input
  ← ?
""",
}


def main():
    tessera = sys.argv[1]
    sample = HERE / "ten.txt"
    sample.write_text("9 1 4 4 7 2 8 3 5 6\n")
    for name, text in SPECS.items():
        path = HERE / f"{name}.tes"
        path.write_text(text)
        only = ["--only", "summarize"] if name == "summary-literal" else []
        for command in (["spec"], ["synth", "--certify", "--input", str(sample)]):
            done = subprocess.run(
                [tessera, command[0], str(path), *only, *command[1:]],
                capture_output=True,
                text=True,
                timeout=120,
            )
            print(f"=== {command[0]} {name}: exit {done.returncode}")
            print((done.stdout + done.stderr).replace(str(HERE) + "/", "").strip())


main()
