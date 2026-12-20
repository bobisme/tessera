# Why can't this schedule work?

The [schedule](../../examples/conflict.rs) starts at 10 and ends at 15. Two individual delays can each last one to three minutes. A separate rule limits their combined duration to four minutes.

```sh
set -o pipefail
cargo run -q --example conflict | mise x lean@4.36.0 -- lean -DwarningAsError=true --stdin
```

Tessera reports three rules, numbered from zero:

| Rule | Relevant bound |
|---|---|
| 0 | Start ≤ 10 |
| 3 | Finish − start ≤ 4 |
| 4 | Finish ≥ 15 |

Adding the inequalities cancels both timestamps and gives `0 ≤ 10 + 4 − 15`, or `0 ≤ −1`. The two individual delay limits play no role. At a finish time of 14 this particular contradiction disappears.

With the input times fixed, Tessera can also [suggest minimal rule changes](repairs.md) and prove each one sufficient.

## Asking for an explanation

`BoundsPlan::run` keeps its existing behavior. Call `explain` separately when a diagnostic is useful:

```rust
if let Some(conflict) = plan.explain(&inputs)? {
    let core = conflict.irreducible(&plan, &inputs)?;
    eprint!("{}", core.render(&plan, &inputs)?);
    let proof = core.lean(&plan, &inputs)?;
}
```

`explain` returns `None` for feasible inputs. Otherwise `cycle` identifies the minimum or maximum side of each participating rule. A conflict can also cite an implicit `i64` endpoint. For example, asking for one more than `i64::MAX` violates the output domain even without a second rule.

`irreducible` optionally removes redundant rules. With inputs and output domains fixed, deleting any retained rule makes **that subset** feasible. Other conflicts can exist elsewhere in the full problem, and another subset may be smaller. The diagnostic never changes the rules.

## Checking the evidence

[`Conflict::verify`](../../src/bounds/conflict.rs) reconstructs the selected bounds from the supplied plan and input values, checks that the terms cancel around a closed loop, and returns the strictly negative sum. It runs in linear time in the certificate length and does not call the solver. Replaying a certificate on changed inputs succeeds only if the same sides still prove a contradiction.

`lean` emits a standalone theorem about the selected inequalities with concrete input values substituted. Lean checks their incompatibility. Source translation, conflict search and irreducibility remain outside the theorem. Very long proofs may exceed Lean's resources.

The diagnostic search uses a separate Bellman–Ford pass with early detection of predecessor cycles. For `n` outputs and `m` rules it uses O(n + m) space and O(n(n + m)) worst-case time. Reduction can rerun the search once per distinct rule in the initial conflict. For long cycles use the original certificate first.

[Tests](../../tests/bounds_conflict.rs) cover altered certificates, signed integer limits, input-only rules, dense graphs, a 100,000-output ring and exhaustive small cases.
