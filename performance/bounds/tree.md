# Inferring a common start from two branches

Three events follow a common start. The first occurs after 1–3 minutes, the second after 4–6, and the third after exactly two. Only the first two timestamps are known.

```sh
cargo run -q --example branching
```

| Observed times | Possible starts | Third event |
|---|---|---|
| 10 and 15 | 9 | 11 |
| 10 and 13 | 7–9 | 9–11 |
| 10 and 16 | None | Impossible |

The first observation puts the start between 7 and 9. Observing the second event at 15 narrows that to 9. The third event must then occur at 11. In the ambiguous case, the third timestamp still depends on the start: choosing 7 and 11 together would violate the two-minute rule.

## How the planner handles branches

[`BoundsPlan`](../../src/bounds/scan.rs) treats each connected group of outputs as a tree if it has no cycle after intersecting repeated bounds. It records parent links in discovery order, using an explicit stack. Processing the links in reverse sends constraints from every leaf toward its root. A child in `[a,b]` whose parent minus child must lie in `[s,t]` restricts the parent to `[a+s,b+t]`. Intersecting those messages combines all branches.

The return pass sends the combined constraints back down. If the parent now lies in `[c,d]`, intersect the child's saved range with `[c−t,d−s]`. The lower endpoints together form one solution, and the upper endpoints form another. When the two agree there is exactly one solution.

Each edge is processed a constant number of times. Parallel rules use the index of the existing parent link, even at a high-degree vertex. Planning and execution on forests take linear time and space in the number of outputs and rules. Any cycle selects dense closure for the entire graph.

## Verification

```sh
mise x lean@4.36.0 -- lean -DwarningAsError=true verification/BoundsTree.lean
```

[`forestExact`](../../verification/BoundsTree.lean) proves the interval algorithm for forests built by adding leaves to independent roots. Failure implies no assignment exists. On success both endpoint assignments satisfy the constraints and enclose every other solution. Rust graph recognition, traversal order and machine arithmetic remain outside the theorem. The planner checks returned assignments against the original rules. [Tests](../../tests/bounds_tree.rs) compare against dense closure and exercise a wide star, repeated edges, disconnected outputs and cycle fallback.
