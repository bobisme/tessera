# Which changes are unavoidable?

In the [two-appointment example](weighted.md), set the price of extending the first deadline to 5. Three schedules now tie at cost 18. Both earliest times must move at least one minute earlier. Neither deadline has to change.

| Move the first earliest time back by | Extend both deadlines by | Schedule | Cost |
|---:|---:|---|---:|
| 1 | 2 | `[4, 8]` | 18 |
| 2 | 1 | `[3, 7]` | 18 |
| 3 | 0 | `[2, 6]` | 18 |

The second earliest time moves by the same amount as the first. One answer determines all four edits and both times.

For independent groups and adaptive question counts, see [how many questions are needed?](interview.md).

```sh
set -o pipefail
cargo run -q --example weighted_repair -- --ties | mise x lean@4.36.0 -- lean -DwarningAsError=true --stdin
```

## Exploring a proposal

`result.optima(&plan, &inputs, &policy)?` verifies the weighted repair and returns `None` for a blocked policy. Otherwise the returned [set](../../src/bounds/conflict/weighted/optima.rs) supports:

- `range(Choice::Change(j))` for the exact amounts available to allowance `j` in policy order. A positive lower endpoint means some relaxation is necessary. Equal endpoints mean the amount is forced.
- `range(Choice::Output(i))` for all possible values of output `i`. Both kinds of ranges use `i128` to accommodate signed outputs and full-width unsigned changes.
- `changes_for(&schedule)` for the required edits, or `None` if the schedule is outside the set.
- `question()` for the widest varying edit, then the widest output when all edits are fixed. Ties favor the first index. This is a heuristic for choosing a useful question. `None` means the proposal is unique.
- `select(choice, value)` for a new set restricted to that answer, with a verified `example()`. The original set and plan stay unchanged. Recompute ranges after each answer: individually possible values can conflict.

## Why one certificate suffices

For any optimum, the weighted sum of the constraints must attain the lower bound given by the same verified flow. Every term contributing to the gap is nonnegative. Consequently each hard bound with positive flow is tight, each priced bound below capacity needs zero change, and a priced bound at capacity needs exactly its signed excess. These conditions also suffice to attain the lower bound.

The residual graph encodes those conditions as differences. Relative to a feasible example, every edge has nonnegative slack. For a difference `y[b] − y[a]`, the shortest slack path from `a` to `b` bounds its increase; the reverse bounds its decrease. To increase it by `k`, shift each vertex by its shortest distance from `a` capped at `k`, then translate the constant vertex back to zero. Clipping preserves every slack inequality. This constructs a witness for every integer in the interval. Two more edges enforce the selected equality for later questions.

Storage is linear in vertices, edges and recorded answers. A range uses at most two Dijkstra searches. Choosing a question can repeat these searches per allowance; outputs share two searches from the constant vertex. No enumeration or further cost optimization is required.

`lean()` emits the original cost proof and a two-way equivalence between the residual description and the original constraints at minimum cost with all recorded answers. This is an instance proof. The Rust translation, shortest-path code and question selection remain outside it. Large instances may exceed Lean's resources.
