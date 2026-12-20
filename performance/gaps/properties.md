# Which gap costs do the rules allow?

Suppose a penalty for a pair of readings starts at zero, never decreases, rises by at most two per step and never exceeds ten. At distance eight it must equal ten.

```rust
let rules = GapProperties::new(2, 10, &[(8, 10)])?;
let solutions = rules.solve()?;
```

Two schedules fit. One starts charging immediately and reaches ten at distance five. The other waits until distance three. The first point of maximum disagreement is **distance three**: the allowed costs range from zero to six. `GapSolutions::Ambiguous` returns both programs and this distance. No reference implementation or score oracle is needed.

The [example](../../examples/gap_properties.rs) explicitly adds a requirement: distance three is free. Now there are only five steps to reach ten. Each must charge exactly two. Monotonicity and the cap fix both ends. The solver returns `GapSolutions::Unique` with rate changes `[(3, 2), (8, -2)]`. `violation` checks the earlier, faster-rising schedule against the new requirement and reports its cost of six at distance three.

Run the example and check the proof:

```sh
set -o pipefail
cargo run -q --example gap_properties | mise x lean@4.36.0 -- lean -DwarningAsError=true --stdin
```

## Why these two schedules suffice

On a span of `n` steps with total rise `r` and maximum step `s`, the increase after `k` steps lies between `max(0, r − (n−k)s)` and `min(r, ks)`. Charging as late or early as possible achieves each bound simultaneously at every distance. A partial step handles indivisible rises. After the last specified point the lower curve stays flat; the upper one rises to the cap. The [solver](../../src/indexed/gaps/properties.rs) compares the maximum widths of these spans without scanning all distances.

The rules assume an unordered pair sum with an integer cost depending only on distance. Lean uses a directed cost that vanishes for nonpositive differences so each pair contributes once. `lean_unique()` emits a proof that the candidate satisfies the rules and that **every** integer function satisfying them equals the candidate. It also connects the score to the sorted sweep, conditional on a correct permutation and prefix partitions. The proof covers the generated instance. The Rust search, pointer logic and checked arithmetic remain outside it.

Contradictory requirements return an error. A valid upper curve that needs a threshold beyond `i64::MAX` also returns a range error. Ambiguous rules cannot produce a uniqueness proof. The choice to add another requirement belongs to the caller.
