# Which combination of changes costs least?

Two appointments must stay exactly four minutes apart. The first has an earliest time of 5 and a deadline of 2. The second has an earliest time of 9 and a deadline of 6. [Changing one bound](repairs.md) cannot resolve both conflicts.

The [example](../../examples/weighted_repair.rs) assigns a price per minute and a limit to each allowed change. Everything omitted stays fixed, including the four-minute separation.

| Allowed change | Price | Limit | Proposed change | Cost |
|---|---:|---:|---|---:|
| Earlier first appointment | 1 | 3 | 5 → 4 | 1 |
| Later first deadline | 4 | 2 | 2 → 4 | 8 |
| Earlier second appointment | 5 | 3 | 9 → 8 | 5 |
| Later second deadline | 1 | 3 | 6 → 8 | 2 |

The schedule `[4, 8]` costs **16**. Raising the first deadline's price from 4 to 8 makes `[2, 6]` optimal at cost 18. At price 5, all three schedules `[2, 6]`, `[3, 7]` and `[4, 8]` tie.

See [exploring all equally cheap repairs](optima.md) to distinguish necessary changes from choices.

```sh
set -o pipefail
cargo run -q --example weighted_repair | mise x lean@4.36.0 -- lean -DwarningAsError=true --stdin
```

`BoundsPlan::weighted_repair(inputs, policy)` returns one optimum, with amounts in policy order and a witness. It leaves the plan unchanged. Each `Allowance` names a distinct minimum or maximum, a positive integer unit cost and a maximum relaxation that keeps the bound in `i64`. Inputs and output domains are protected. The objective is the sum of price times amount; there is no extra charge for touching a rule.

`Blocked` contains a contradiction at the maximum allowed relaxations. Those bounds admit every assignment that could work with smaller changes. Use `WeightedRepair::verify` to check the result against the policy; the underlying conflict refers to those relaxed bounds. Invalid policies and arithmetic errors return `Err`.

## Why the cost is optimal

The [optimizer](../../src/bounds/conflict/weighted.rs) represents each inequality as an edge `u → v` with `y[v] − y[u] ≤ w`. Each editable side has two copies: a hard bound at the maximum relaxation and a priced bound at the original value. The priced edge's flow capacity equals its unit price.

The solver cancels negative cycles, allowing reverse edges to undo earlier choices. When none remain, shortest-path distances give the witness after shifting the constant vertex to zero. Each priced edge needs exactly the positive part of its original violation.

`verify` checks the assignment, limits and price. It also checks nonnegative edge multipliers that balance at every vertex. Multiplying any feasible assignment's inequalities by these numbers and adding cancels all output variables. The result bounds its cost below by `−Σ multiplier × w`, since each priced multiplier is at most its unit price. The proposed assignment attains that bound: every positive multiplier uses a tight inequality and every positive change uses its full unit price as multiplier.

Verification takes linear time in the network size. Search uses linear space, but cycle cancellation can take many iterations. The optional Lean export proves attainability and a lower bound over all allowed integer changes for the supplied instance, or a contradiction at full relaxation. Lean resources may limit large instances. The source translation and Rust optimizer remain outside those proofs.

[Tests](../../tests/bounds_weighted.rs) compare against exhaustive assignment search and exercise ties, blocked policies, integer extremes and altered evidence.
