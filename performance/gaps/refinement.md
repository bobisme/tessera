# Learning where a gap formula fails

Run from the repository root. Progress goes to stderr and the standalone proof goes to Lean:

```sh
set -o pipefail
cargo run -q --example gap_refine | mise x lean@4.36.0 -- lean -DwarningAsError=true --stdin
```

The [example](../../examples/gap_refine.rs) charges twice the distance between each unordered pair, plus two extra units only at distance 86. Even very distant observations can miss the surcharge.

1. The initial samples suggest a straight line. The checker asks about distance 86.
2. The higher charge suggests a rate increase at 85. The checker asks about 128, where the proposed formula now charges too much.
3. The revised formula changes rate at 85, 86 and 87. Lean checks the resulting sweep against the rate specification.

[`GapLaw::refine`](../../src/indexed/gaps/refine.rs) assumes a sum of pair costs with zero cost at distance zero. It receives no curvature or last-change bound. It measures the rates at both ends of an interval and compares them with the average rate. When they disagree it bisects. When they agree it tries a line, subject to all prior observations and further challenges. `shape()` describes this conjecture. `hinges()` lists the initial rate if nonzero and all subsequent signed changes.

The search counts distinct calls to the score oracle. `challenges` records separate information from a checker that can inspect the proposed formula. The supplied `challenge_bands` checker knows the reference rates. It tests one point past the last change and the union of both formulas' breakpoints, in descending order. Between breakpoints the difference is affine, so equal endpoints suffice there. The final point checks the remaining slope. A challenge may disclose a breakpoint. These are stronger inputs than the [observation-only experiment](README.md).

Every challenge must disagree when sampled. Budget exhaustion returns no fit. A checker that stops early can leave a false conjecture. Only the separate Lean export checks the mathematical identity, assuming a permutation and correct prefix partitions. The Rust sweep uses checked arithmetic; signed terms can overflow before cancellation. Ordinary execution is unchanged.
