# Solving sparse cycles

Two consecutive delays each take one to three minutes. An independent rule limits the total to four minutes. The direct link between start and finish closes a triangle.

```sh
cargo run -q --example cycle
```

Starting at 10 and finishing at 12 forces the middle time to 11. Finishing at 14 allows 11 through 13. Finishing at 15 violates the total limit even though the individual delays could fit.

## How many passes are enough?

[`BoundsPlan`](../../src/bounds/scan.rs) builds a spanning tree for each connected component of unknown outputs. Each distinct remaining link is a **chord**. Multiple constraints between the same two outputs intersect into one interval. `Strategy::Cyclic { chords }` reports the total number of chords across all components.

1. Run the [two-way tree pass](tree.md) to propagate every bound along tree paths.
2. Intersect the ranges at both ends of each chord. Stop if nothing changed. Any empty range means no solution.
3. Repeat only within that component. With `n` vertices and `k` chords, a change on the final chord check after `1 + min(k, n−1)` tree passes means no solution.

To see why, write each directed constraint as `x[j] ≤ x[i] + w`. Every cycle has nonnegative total weight if a feasible assignment exists: sum its inequalities and the variables cancel. Removing a loop from a path can therefore only improve its bound. A simple path uses at most `n−1` edges and at most `k` chords. Each additional pass propagates paths with one more chord. Negating the variables gives the same argument for lower bounds.

The limit matters when the rules contradict one another by one unit around a long ring. Waiting for a full-width integer range to become empty could otherwise take nearly 2⁶⁴ rounds.

For a sparse component with `m` distinct links, propagation takes O((n + m)(1 + min(k, n−1))) time and linear space. One cycle costs at most two tree passes. The planner builds adjacency lists and checks source rules in linear time. For dense graphs it uses the existing matrix solver when the total chord count reaches both `s` and `floor(s²/4)`, with `s = inputs + outputs + 1`. This is a structural heuristic; no timing crossover is claimed.

## Proof and checks

```sh
mise x lean@4.36.0 -- lean -DwarningAsError=true verification/BoundsCycle.lean
```

[Lean](../../verification/BoundsCycle.lean) proves the stopping rule for bounds derived from relaxations, assuming each sweep propagates tree inequalities and every chord from the previous round. The proof subtracts a feasible assignment to make individual edge costs nonnegative. Rust graph construction, arithmetic and correspondence to these sweep assumptions remain outside the proof. Returned assignments are checked against the original rules.

[Tests](../../tests/bounds_cycle.rs) compare sparse results with dense closure, exercise a 100,000-vertex ring and 10,000 independent triangles, and force several rounds with links visited in the opposite order to propagation.
