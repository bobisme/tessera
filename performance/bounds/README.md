# A schedule from three rules

For arbitrary-length sequences, see [solving neighboring constraints with two scans](scan.md).
For shared dependencies, see [propagating bounds through trees](tree.md).
For loops, see [bounding the number of tree passes](cycles.md).
For impossible assignments, see [explaining a contradiction](conflicts.md).
For alternatives that preserve all other bounds, see [finding the smallest one-bound changes](repairs.md).
When several rules must change together, see [minimizing the total cost](weighted.md).

The input holds opening time and deadline. The output holds two appointments. The first appointment starts 2–5 minutes after opening. The second starts 3–6 minutes after the first. The deadline follows the second by 1–4 minutes.

The [example](../../examples/relative.rs) compiles these requirements once. The same program handles all three inputs:

| Input | Result |
|---|---|
| `[10, 16]` | Only `[12, 15]` works. |
| `[10, 19]` | `[12, 15]` and `[15, 18]` both work. Ask about the first appointment. |
| `[10, 15]` | No schedule fits. |

```sh
set -o pipefail
cargo run -q --example relative | mise x lean@4.36.0 -- lean -DwarningAsError=true --stdin
```

The program writes results to stderr and a standalone proof to stdout. Lean is optional for execution.

## What gets compiled

The experimental Rust API [`tessera::bounds`](../../src/bounds.rs) accepts fixed input and output lengths and constraints of the form `min ≤ to − from ≤ max`. Either slot can be an input or output. Each rule gives two directed upper bounds. Adding bounds along paths yields new ones. The compiler computes shortest paths once, including bounds for the signed 64-bit output domain.

For example, the earliest first appointment is the larger of `opening + 2` and `deadline − 10` on feasible inputs. The latter bound follows from the maximum six minutes between appointments and four minutes before deadline. The latest first appointment is the smaller of `opening + 5` and `deadline − 4`.

Each compiled row takes a minimum or maximum of shifted inputs and a constant. Triangle inequalities ensure that choosing all lower endpoints together satisfies the constraints whenever any assignment does. The same holds for the upper endpoints. **Mixing individual coordinates from different schedules can violate the rules.** Execution checks both complete arrays against the original constraints. If they differ, the program returns both and suggests the first coordinate with the widest range. It never silently selects one.

For `n` slots including the constant node, compilation uses O(n³) time and O(n²) space. Execution uses O(inputs × outputs + outputs + rules) time. Differences use mathematical integer semantics with widened Rust arithmetic. This API targets small, fixed shapes and does not alter the language parser.

## Guarantees

For the supplied rules, Lean checks that every feasible output lies between the two synthesized arrays, that feasibility is equivalent to both arrays satisfying the original rules, and that agreement forces every feasible output to equal the lower array. These statements quantify over the inputs. They cover the generated formulas; the Rust compiler, runtime and choice of question remain outside the proof. Larger formulas can exhaust Lean's proof budget.

The [tests](../../tests/bounds.rs) enumerate small cyclic examples, cover disconnected outputs and integer limits, and require Lean to reject a deliberately changed formula.
